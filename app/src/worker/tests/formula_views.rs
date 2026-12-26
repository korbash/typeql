use super::*;
use typeql_core::read_model::InventoryScope;

const FILE: &str = "lua/sample/project.lua";
const SOURCE: &str = r#"local shop = tq.namespace("shop")
local taxes = tq.namespace("taxes")
tq.use(shop)
tq.use(taxes, {rename = {cost = "tax"}})
tq.set_default_namespace(shop)
shop.Deal = tq.dimension{key=tq.Integer}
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
    json!(crate::protocol::SavedAddress {
        name: name.into(),
        namespace: namespace.into(),
        cell: declaration.cell.to_string(),
        domain: key.split_once('\0').map(|(_, domain)| domain.into()),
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

fn types(
    fixture: &Fixture,
    worker: &mut Worker,
    address: &Value,
    direction: &str,
    depth: u8,
) -> Value {
    let request = json!({
        "method":"open", "selector":{"saved":address},
        "options":{"kind":"types", "direction":direction, "depth":depth}
    });
    let input = json!({"args":["--explorer",request.to_string()]});
    crate::requests::evaluate_explorer(worker, &fixture.root, &input).unwrap()
}

fn inclusions(packet: &Value) -> Vec<(String, String)> {
    let view = &packet["view"];
    let name = |id: &Value| {
        let n = view["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == *id)
            .unwrap();
        assert_eq!(n["saved"]["name"], n["name"], "{n}");
        assert!(
            n["url"].as_str().is_some_and(|url| url.starts_with("/c/")),
            "{n}"
        );
        n["name"].as_str().unwrap().to_string()
    };
    let mut edges = view["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| {
            assert_eq!(edge["name"], "⊆");
            (name(&edge["source"]), name(&edge["target"]))
        })
        .collect::<Vec<_>>();
    edges.sort();
    edges
}

#[test]
fn saved_union_keeps_its_formula_branch_addresses_and_metric_graph() {
    let fixture = Fixture::new();
    let source = r#"local n = tq.namespace("shop")
tq.use(n)
n.First = tq.dimension{key=tq.Integer}
n.Second = tq.dimension{key=tq.Integer}
n.All = tq.one_of{n.First, n.Second}
n.All:with_namespace(n).rank = 1
return true
"#;
    fs::write(fixture.root.join(FILE), source).unwrap();
    let mut worker = fixture.worker();
    let _ = fixture.hover_at(&mut worker, FILE, "All =");
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let all = address(&host, "All");
    let before = host.published().unwrap().cells().unwrap();
    let packet = types(&fixture, &mut worker, &all, "both", 1);
    let doc = &packet["document"];
    assert_eq!(doc["cellFormula"]["operation"], "check-field-destination");
    // The stored union canonicalizes its inputs by CellId.
    assert!(
        matches!(
            doc["formula"]["code"].as_str(),
            Some("tq.one_of{First, Second}" | "tq.one_of{Second, First}")
        ),
        "{doc}"
    );
    assert_eq!(doc["saved"], all);
    assert_eq!(packet["view"]["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(
        inclusions(&packet),
        [
            ("First".into(), "All".into()),
            ("Second".into(), "All".into())
        ]
    );
    for name in ["First", "Second"] {
        let node = packet["view"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == name)
            .unwrap();
        assert_eq!(node["saved"], address(&host, name));
        let branch = types(&fixture, &mut worker, &node["saved"], "out", 1);
        assert_eq!(inclusions(&branch), [(name.into(), "All".into())]);
    }
    let metric = open(&fixture, &mut worker, &all, Some("expanded"));
    assert_eq!(metric["document"]["formula"], doc["formula"]);
    let edges = metric["view"]["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0]["saved"], address(&host, "rank"));
    let author = open(&fixture, &mut worker, &all, Some("source"));
    assert_eq!(
        author["document"]["sourceCode"]["code"],
        "n.All = tq.one_of{n.First, n.Second}"
    );
    assert_eq!(host.published().unwrap().cells().unwrap(), before);
}

#[test]
fn saved_inclusions_follow_structural_witnesses_without_reversing_predicates() {
    let fixture = Fixture::new();
    let source = r#"local n = tq.namespace("shop")
tq.use(n)
tq.set_default_namespace(n)
n.Base = tq.dimension{key=tq.Integer}
n.Base:declare("rank", tq.Integer)
n.Child = tq.dimension(n.Base)
n.Low = n.Base:filter(n.Base.rank:lt(5))
n.High = n.Base:filter(n.Base.rank:gt(5))
n.Other = tq.dimension{key=tq.Integer}
n.Group = tq.one_of{n.Child, n.Other}
n.All = tq.one_of{n.Low, n.Group}
n.Part = tq.one_of{n.Other, n.Base:filter(n.Base.rank:eq(5))}
return true
"#;
    fs::write(fixture.root.join(FILE), source).unwrap();
    let mut worker = fixture.worker();
    let _ = fixture.hover_at(&mut worker, FILE, "All =");
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let all = address(&host, "All");
    let nested = types(&fixture, &mut worker, &all, "in", 2);
    assert_eq!(
        inclusions(&nested),
        [
            ("Child".into(), "Group".into()),
            ("Group".into(), "All".into()),
            ("Low".into(), "All".into()),
            ("Other".into(), "Group".into()),
        ]
    );
    let base = types(&fixture, &mut worker, &address(&host, "Base"), "both", 1);
    assert_eq!(
        inclusions(&base),
        [
            ("Child".into(), "Base".into()),
            ("High".into(), "Base".into()),
            ("Low".into(), "Base".into()),
        ]
    );
    let part = types(&fixture, &mut worker, &address(&host, "Part"), "both", 1);
    assert_eq!(inclusions(&part), [("Other".into(), "Part".into())]);
    let low = types(&fixture, &mut worker, &address(&host, "Low"), "out", 1);
    assert_eq!(
        inclusions(&low),
        [("Low".into(), "All".into()), ("Low".into(), "Base".into()),]
    );
}

#[test]
fn saved_type_navigation_keeps_the_selected_alias_and_excludes_disabled_branches() {
    let fixture = Fixture::new();
    let source = r#"local n = tq.namespace("shop")
local extra = tq.namespace("extra")
n.Event = tq.dimension{key=tq.Integer}
extra.Event = tq.dimension{key=tq.Integer}
n.Alias = n.Event
local variants = {n.Alias, extra.Event}
n.All = tq.one_of(variants)
return true
"#;
    fs::write(fixture.root.join(FILE), source).unwrap();
    let mut worker = fixture.worker();
    let _ = fixture.hover_at(&mut worker, FILE, "All =");
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let all = address(&host, "All");
    let packet = types(&fixture, &mut worker, &all, "both", 1);
    let links = packet["document"]["related"]["narrower"]
        .as_array()
        .unwrap();
    assert_eq!(links.len(), 2);
    let alias = address(&host, "Alias");
    assert!(links
        .iter()
        .any(|link| link["saved"] == address_in(&host, "extra", "Event")));
    let branch = links.iter().find(|link| link["saved"] == alias).unwrap();
    let request = |worker: &mut Worker, options: Value| {
        let request = json!({"method":"open", "selector":{"saved":all}, "options":options});
        let input = json!({"args":["--explorer",request.to_string()]});
        crate::requests::evaluate_explorer(worker, &fixture.root, &input).unwrap()
    };
    let focused = request(
        &mut worker,
        json!({
            "kind":"types", "direction":"out", "focusLink":{"reference":branch["reference"]}
        }),
    );
    assert_eq!(inclusions(&focused), [("Alias".into(), "All".into())]);
    let hidden = request(
        &mut worker,
        json!({"kind":"types","direction":"both","disabled":[FILE]}),
    );
    assert!(inclusions(&hidden).is_empty());
    assert_eq!(hidden["view"]["nodes"].as_array().unwrap().len(), 1);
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
shop.Deal = tq.dimension{key=tq.Integer}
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
shop.Deal = tq.dimension{key=tq.Integer}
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
