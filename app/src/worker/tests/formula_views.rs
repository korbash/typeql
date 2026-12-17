use super::*;
use typeql_core::read_model::InventoryScope;

const FILE: &str = "lua/sample/project.lua";
const SOURCE: &str = r#"local shop = tq.namespace("shop")
local taxes = tq.namespace("taxes")
tq.use(shop)
tq.use(taxes, {rename = {cost = "tax"}})
tq.set_default_namespace(shop)
shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("price", tq.Number)
Deal:declare("quantity", tq.Number)
Deal:declare("cost", tq.Number)
Deal:with_namespace(taxes):declare("cost", tq.Number)
Deal.revenue = Deal.price * Deal.quantity
Deal.profit = Deal.revenue - Deal.cost
local numerator = Deal.profit
Deal.margin = numerator / Deal.revenue
Deal.adjusted = (Deal.profit + 1) * (Deal.revenue - 2)
Deal.taxed = Deal.tax + Deal:with_namespace(taxes).cost
Deal:declare("parent", Deal)
Deal.total = Deal.revenue:sum{by = Deal.parent}
return true
"#;

fn address(host: &Host, name: &str) -> Value {
    address_in(host, "shop", name)
}

pub(super) fn address_in(host: &Host, namespace: &str, name: &str) -> Value {
    let (key, declaration) = host
        .published()
        .unwrap()
        .names()
        .unwrap()
        .into_iter()
        .find_map(|(scope, key, declaration)| {
            (scope == InventoryScope::Namespace(namespace.into())
                && key.split('\0').next() == Some(name))
            .then_some((key, declaration))
        })
        .unwrap_or_else(|| panic!("missing {namespace}.{name}"));
    json!({
        "name": name, "namespace": namespace, "cell": declaration.cell.to_string(),
        "domain": key.split_once('\0').map(|(_, domain)| domain),
    })
}

pub(super) fn open(
    fixture: &Fixture,
    worker: &mut Worker,
    address: &Value,
    mode: Option<&str>,
) -> Value {
    let mut request = json!({"method":"open", "selector":{"saved":address}});
    if let Some(mode) = mode {
        request["options"] = json!({"formulaView":mode, "kind":"graph"});
    }
    let input = json!({"args":["--explorer",request.to_string()]});
    crate::requests::evaluate_explorer(worker, &fixture.root, &input).unwrap()
}

#[test]
fn compact_expanded_and_author_views_share_the_published_formula() {
    let fixture = Fixture::new();
    let path = fixture.root.join(FILE);
    fs::write(&path, SOURCE).unwrap();
    let mut worker = fixture.worker();
    let hover = fixture.hover_at(&mut worker, FILE, "margin =");
    let compact = "Deal.profit / Deal.revenue";
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains(compact)),
        "{hover}"
    );
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let pinned = host.published().unwrap();
    let before = pinned.cells().unwrap();
    let calls = host.stats().unwrap()["calls"].clone();
    let margin = address(&host, "margin");
    let response = open(&fixture, &mut worker, &margin, None);
    let doc = &response["document"];
    assert_eq!(doc["formula"]["code"], compact);
    assert_eq!(doc["formula"]["language"], "TypeQL");
    assert_eq!(
        doc["formula"]["dependencies"][0]["saved"],
        address(&host, "profit")
    );
    assert_eq!(
        doc["formula"]["dependencies"][1]["saved"],
        address(&host, "revenue")
    );
    assert!(doc.get("sourceCode").is_none());
    let expanded = open(&fixture, &mut worker, &margin, Some("expanded"));
    assert_eq!(expanded["document"]["formula"]["code"],
        "Deal.profit / Deal.revenue\nDeal.profit = Deal.revenue - Deal.cost\nDeal.revenue = Deal.price * Deal.quantity");
    assert!(expanded["document"].get("sourceCode").is_none());
    let author = open(&fixture, &mut worker, &margin, Some("source"));
    assert_eq!(
        author["document"]["sourceCode"]["code"],
        "Deal.margin = numerator / Deal.revenue"
    );
    assert_eq!(author["document"]["sourceCode"]["line"], 15);
    assert_eq!(author["document"]["formula"], doc["formula"]);
    assert_eq!(host.stats().unwrap()["calls"], calls);
    assert_eq!(host.published().unwrap().cells().unwrap(), before);
    assert!(worker.process.is_none());

    let multiline = "  Deal.margin = numerator\r\n   / Deal.revenue  -- маржа";
    let moved = format!(
        "-- Смещение\n{}",
        SOURCE.replace("Deal.margin = numerator / Deal.revenue", multiline)
    );
    fs::write(&path, moved).unwrap();
    publish_saved_change(&worker, &path).unwrap();
    let after = open(&fixture, &mut worker, &margin, Some("source"));
    assert_eq!(after["document"]["sourceCode"]["code"], multiline);
    assert_eq!(after["document"]["sourceCode"]["line"], 16);
    assert_eq!(after["document"]["saved"], margin);
    assert_eq!(after["document"]["formula"]["code"], compact);
    assert_eq!(host.published().unwrap().cells().unwrap(), before);

    // The pinned reader still presents the text paired with its own Cell, even
    // after a newer revision has published different trivia on disk.
    let request = crate::requests::explorer_args(
        &[
            "--explorer".into(),
            json!({"method":"open", "selector":{"saved":margin}, "options":{"formulaView":"source"}})
                .to_string(),
        ],
        |_| unreachable!(),
    )
    .unwrap();
    let old = serde_json::to_value(pinned.explorer(request).unwrap()).unwrap();
    assert_eq!(
        old["document"]["sourceCode"],
        author["document"]["sourceCode"]
    );
}

#[test]
fn expanded_view_preserves_two_metric_names_for_a_single_computation() {
    let fixture = Fixture::new();
    let model = SOURCE.replace(
        "return true",
        "local x = Deal.price * 2\nDeal.foo = x\nDeal.bar = x\nDeal.paired = Deal.foo + Deal.bar\nreturn true",
    );
    fs::write(fixture.root.join(FILE), model).unwrap();
    let mut worker = fixture.worker();
    let _ = fixture.hover_at(&mut worker, FILE, "paired =");
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let paired = address(&host, "paired");
    let opened = open(&fixture, &mut worker, &paired, Some("expanded"));
    let formula = &opened["document"]["formula"];
    assert_eq!(
        formula["code"],
        "Deal.foo + Deal.bar\nDeal.foo = Deal.price * 2\nDeal.bar = Deal.foo"
    );
    let foo = address(&host, "foo");
    let bar = address(&host, "bar");
    assert_eq!(foo["cell"], bar["cell"]);
    assert_eq!(formula["dependencies"][0]["saved"], foo);
    assert_eq!(formula["dependencies"][1]["saved"], bar);
}

#[test]
fn direct_source_fields_keep_their_namespaces_and_declaration_links() {
    let fixture = Fixture::new();
    let model = r#"local shop = tq.namespace("shop")
local a = tq.namespace("a")
local b = tq.namespace("b")
tq.use(shop)
tq.set_default_namespace(shop)
shop.Deal = tq.dimension()
local Deal = shop.Deal
local x = Deal:with_namespace(a):declare("cost", tq.Integer)
local y = Deal:with_namespace(b):declare("cost", tq.Integer)
Deal.delta = x - y
return true
"#;
    fs::write(fixture.root.join(FILE), model).unwrap();
    let mut worker = fixture.worker();
    let hover = fixture.hover_at(&mut worker, FILE, "delta =");
    let expected = "Deal:with_namespace(a).cost - Deal:with_namespace(b).cost";
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains(expected)),
        "{hover}"
    );
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let delta = address(&host, "delta");
    for mode in ["compact", "expanded"] {
        let opened = open(&fixture, &mut worker, &delta, Some(mode));
        let formula = &opened["document"]["formula"];
        assert_eq!(formula["code"], expected);
        let links = formula["dependencies"].as_array().unwrap();
        assert_eq!(links.len(), 2);
        for (link, ns) in links.iter().zip(["a", "b"]) {
            assert_eq!(link["name"], format!("Deal:with_namespace({ns}).cost"));
            assert_eq!(link["saved"], address_in(&host, ns, "cost"));
            assert_eq!(link["namespace"], ns);
        }
    }
}

#[test]
fn scoped_columns_keep_exact_metric_publications_and_each_imported_name() {
    let fixture = Fixture::new();
    let model = r#"local shop = tq.namespace("shop")
tq.use(shop)
tq.use(shop, {only = {"price"}, rename = {price = "gross"}})
tq.use(shop, {only = {"price"}, rename = {price = "base"}})
tq.set_default_namespace(shop)
shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("price", tq.Number)
local x = Deal.price * 2
Deal.foo = x
Deal.bar = x
return true
"#;
    fs::write(fixture.root.join(FILE), model).unwrap();
    let mut worker = fixture.worker();
    let _ = fixture.hover_at(&mut worker, FILE, "foo =");
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let root = open(
        &fixture,
        &mut worker,
        &address(&host, "Deal"),
        Some("compact"),
    );
    let foo = address(&host, "foo");
    let bar = address(&host, "bar");
    let price = address(&host, "price");
    assert_eq!(foo["cell"], bar["cell"]);
    assert_ne!(foo, bar);
    for items in [
        &root["document"]["metrics"],
        &root["view"]["scope"]["document"]["metrics"],
        &root["view"]["edges"],
    ] {
        let links = items.as_array().unwrap();
        assert_eq!(links.len(), 5, "{items}");
        for (name, address) in [
            ("foo", &foo),
            ("bar", &bar),
            ("price", &price),
            ("gross", &price),
            ("base", &price),
        ] {
            let link = links
                .iter()
                .find(|link| link["name"] == name)
                .unwrap_or_else(|| panic!("missing {name} in {items}"));
            assert!(address["domain"].is_string());
            assert_eq!(&link["saved"], address);
        }
    }
}

#[test]
fn compact_formula_preserves_anonymous_grouping_selected_names_and_saved_links() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join(FILE), SOURCE).unwrap();
    let mut worker = fixture.worker();
    let _ = fixture.hover_at(&mut worker, FILE, "adjusted =");
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let root = open(
        &fixture,
        &mut worker,
        &address(&host, "Deal"),
        Some("compact"),
    );
    for (name, expression) in [
        ("adjusted", "(Deal.profit + 1) * (Deal.revenue - 2)"),
        ("taxed", "Deal.tax + Deal:with_namespace(taxes).cost"),
        ("total", "Deal.revenue:sum{by = Deal.parent}"),
    ] {
        let metric = root["document"]["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|metric| metric["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {root}"));
        assert_eq!(metric["saved"], address(&host, name));
        let opened = open(&fixture, &mut worker, &metric["saved"], None);
        let formula = &opened["document"]["formula"];
        assert_eq!(formula["code"], expression);
        if name == "taxed" {
            let links = formula["dependencies"].as_array().unwrap();
            assert_eq!(links.len(), 1);
            assert_eq!(links[0]["saved"]["namespace"], "taxes");
            assert_eq!(links[0]["saved"]["name"], "cost");
            let expanded = open(&fixture, &mut worker, &metric["saved"], Some("expanded"));
            let formula = &expanded["document"]["formula"];
            assert_eq!(
                formula["code"],
                "Deal:with_namespace(taxes).cost + Deal:with_namespace(taxes).cost"
            );
            assert_eq!(
                formula["dependencies"][0]["name"],
                "Deal:with_namespace(taxes).cost"
            );
        }
    }
}
