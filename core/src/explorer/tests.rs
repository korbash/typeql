use super::{
    graph,
    model::*,
    navigation::{self, Entry, Navigation, Space},
    views::{self, Options, Scoped},
    visibility::{self, Visibility},
};
use crate::{
    formula::{Expression, ExpressionKind},
    read_model::{ExplorerOutput, ExplorerRequest, SavedOpen},
    semantic_plan::{
        identity::{BaseIdentity, NominalDeclKey},
        values::{Completed, MetricPlan, MetricType, SetPlan, Source, StaticType, Value},
        Expr, Type,
    },
    storage::{
        cell_operation::Operation, CellFormula, CellId, CellName, DeclarationLocation, NameMetadata,
    },
    Engine, Transaction,
};
use std::collections::{BTreeMap, HashSet};
use typeql_protocol::protocol::SavedAddress;

// Persist typed declarations, then use the actual saved Explorer reader to
// construct each document. Link paths and aliases model the inputs of the
// view operations from those addresses. The fixture does not publish an extra
// catalogue or reconstruct the removed HTTP Explorer API.
struct Saved {
    engine: Engine,
}
impl Saved {
    fn new() -> Self {
        let engine = Engine::memory().unwrap();
        engine.0.command(Transaction::Begin).unwrap();
        Self { engine }
    }
    fn put(&self, key: &str, value: Value, dtype: StaticType) -> CellId {
        let store = &self.engine.0.store;
        store
            .save_cell(
                CellFormula {
                    operation: Operation::fixture(key.into(), 1.into()),
                    inputs: vec![],
                },
                Completed::new(value, dtype).unwrap(),
            )
            .unwrap()
    }
    fn bind(&self, namespace: &str, name: &str, file: &str, cell: &CellId) -> SavedAddress {
        self.engine
            .0
            .store
            .cell_bind(
                namespace,
                name,
                &CellName {
                    source: None,
                    cell: cell.clone(),
                    metadata: NameMetadata::fixture(
                        "fixture",
                        Some(DeclarationLocation {
                            path: file.into(),
                            line: 2,
                        }),
                        None,
                    ),
                },
            )
            .unwrap();
        SavedAddress {
            namespace: namespace.into(),
            name: name.into(),
            cell: cell.to_string(),
            domain: None,
        }
    }
    fn dimension(&self, namespace: &str, name: &str, file: &str) -> (SavedAddress, Type) {
        let dtype = Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: namespace.into(),
            name: name.into(),
        }));
        let cell = self.put(
            &format!("{namespace}.{name}"),
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: None,
            },
            StaticType::Set(dtype.clone()),
        );
        (self.bind(namespace, name, file, &cell), dtype)
    }
    fn metric(&self, key: &str, source: &Type, target: &Type) -> CellId {
        self.put(
            key,
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Nominal {
                    domain: source.clone(),
                },
                expression: Expr::Node(Box::new(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Literal { value: 1.into() },
                })),
                properties: crate::metric_properties::Properties { nullable: false },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: source.clone(),
                result: target.clone(),
            }),
        )
    }
    fn publish(&self) {
        self.engine.0.command(Transaction::Commit).unwrap();
    }
    fn document(&self, address: &SavedAddress) -> Document {
        let opened = self
            .engine
            .published()
            .unwrap()
            .explorer(ExplorerRequest::Open(SavedOpen {
                address: address.clone(),
                document_url: None,
                options: None,
            }))
            .unwrap();
        let ExplorerOutput::Document(opened) = opened else {
            panic!("expected an Explorer document");
        };
        let mut document = opened.document.document;
        let path = format!("{}.{}", address.namespace, address.name);
        document.link.path = Some(path.clone());
        document.link.exports = vec![Export {
            namespace: address.namespace.clone(),
            name: address.name.clone(),
            path: Some(path),
        }];
        document.link.display_name = None;
        // Complete saved dimensions now carry their system `id` metric; the
        // fixtures add only the metrics they publish explicitly.
        document.metrics.retain(|metric| metric.link.name != "id");
        document
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).into()).collect()
}

fn entry(link: &Link) -> Entry {
    let kind = match link.kind {
        Some(LinkKind::Dimension) => "dimension",
        Some(LinkKind::Function) => "function",
        Some(LinkKind::Metric) => "metric",
        other => panic!("unexpected export kind {other:?}"),
    };
    Entry {
        name: link.name.clone(),
        kind: Some(kind.into()),
        path: link.path.clone(),
        semantic_id: link.semantic_id.clone(),
        definition: link.definition.clone(),
        ..Entry::default()
    }
}

fn space(name: &str, exports: Vec<Entry>) -> Space {
    Space {
        name: name.into(),
        exports,
        ..Space::default()
    }
}

fn declaration_node(documents: &[&Document]) -> Node {
    let link = documents[0].link.clone();
    assert!(documents
        .iter()
        .all(|doc| doc.link.semantic_id == link.semantic_id));
    Node {
        id: link.identity(),
        link,
        declarations: documents
            .iter()
            .map(|document| document.link.clone())
            .collect(),
        ..Node::default()
    }
}

fn options(order: &[&str]) -> Options {
    Options {
        kind: "graph".into(),
        depth: 1,
        direction: "out".into(),
        order: Some(strings(order)),
        ..Options::default()
    }
}

fn view(graph: &Graph, document: &Document, options: &Options) -> views::View {
    let order = options.order.as_deref();
    let navigation = Navigation::new(&graph.namespaces, order.unwrap_or_default());
    let scope = Scoped::with_navigation(
        "tests".into(),
        graph,
        document,
        order,
        &options.disabled.iter().cloned().collect(),
        std::rc::Rc::new(navigation),
    );
    views::view(graph, &scope, options)
}

struct GraphFixture {
    root: Document,
    graph: Graph,
}

impl GraphFixture {
    fn small() -> Self {
        let saved = Saved::new();
        let (root, root_type) = saved.dimension("orders", "Orders", "lua/shop/orders.lua");
        let (money, money_type) = saved.dimension("orders", "Money", "lua/shop/money.lua");
        let (bridge, bridge_type) = saved.dimension("orders", "Bridge", "lua/shop/bridge.lua");
        let (remote, remote_type) = saved.dimension("orders", "Remote", "lua/shop/remote.lua");
        let amount = saved.metric("amount", &root_type, &money_type);
        let cost = saved.metric("cost", &root_type, &money_type);
        let attach = saved.metric("attach", &root_type, &bridge_type);
        let detail = saved.metric("detail", &bridge_type, &money_type);
        let remote_cost = saved.metric("remote_cost", &remote_type, &money_type);
        let exports = [
            (
                "sales",
                vec![saved.bind("sales", "amount", "lua/shop/sales.lua", &amount)],
            ),
            (
                "finance",
                vec![
                    saved.bind("finance", "alias", "lua/shop/finance.lua", &amount),
                    saved.bind("finance", "cost", "lua/shop/finance.lua", &cost),
                ],
            ),
            (
                "route",
                vec![
                    saved.bind("route", "attach", "lua/shop/route.lua", &attach),
                    saved.bind("route", "detail", "lua/shop/route.lua", &detail),
                ],
            ),
            (
                "raw",
                vec![saved.bind("raw", "remote_cost", "lua/shop/raw.lua", &remote_cost)],
            ),
        ];
        saved.publish();
        let mut root = saved.document(&root);
        let mut bridge = saved.document(&bridge);
        let bridge_path = bridge.link.path.clone();
        let mut remote = saved.document(&remote);
        let money = saved.document(&money);
        let namespaces = exports
            .iter()
            .map(|(namespace, addresses)| {
                let entries = addresses
                    .iter()
                    .map(|address| {
                        let mut metric = saved.document(address);
                        let domain = match address.name.as_str() {
                            "detail" => &mut bridge,
                            "remote_cost" => &mut remote,
                            _ => &mut root,
                        };
                        metric.types[0].path = if address.name == "attach" {
                            bridge_path.clone()
                        } else {
                            money.link.path.clone()
                        };
                        let entry = entry(&metric.link);
                        domain.metrics.push(metric);
                        entry
                    })
                    .collect();
                space(namespace, entries)
            })
            .collect();
        root.references = BTreeMap::from([("bridge".into(), bridge), ("remote".into(), remote)]);
        let graph = graph::merge(
            &root,
            "",
            &Graph {
                namespaces,
                ..Graph::default()
            },
            None,
            None,
        );
        Self { root, graph }
    }

    fn view(&self, options: &Options) -> views::View {
        view(&self.graph, &self.root, options)
    }

    fn node(&self, path: &str) -> &Node {
        self.graph
            .nodes
            .iter()
            .find(|node| node.link.path.as_deref() == Some(path))
            .unwrap()
    }
}

fn labels(edges: &[Edge]) -> Vec<&str> {
    let mut labels: Vec<_> = edges.iter().map(|edge| edge.link.label()).collect();
    labels.sort_unstable();
    labels
}

#[test]
fn saved_graph_focus_and_context_follow_declarations_and_removed_links_fall_back() {
    let fixture = GraphFixture::small();
    let root = fixture.node("orders.Orders");
    let money = fixture.node("orders.Money");
    let mut options = Options {
        focus: Some("stale focus id".into()),
        context: Some("stale context id".into()),
        focus_link: Some(root.link.clone()),
        context_link: Some(money.link.clone()),
        ..options(&["sales"])
    };
    let restored = fixture.view(&options);
    assert_eq!(restored.focus, root.id);
    assert_eq!(restored.context, money.id);
    assert_eq!(restored.incoming, 1);
    assert!(restored.drawing.nodes.iter().any(|node| node.id == root.id));

    options.focus_link.as_mut().unwrap().path = Some("orders.RemovedRoot".into());
    options.context_link.as_mut().unwrap().path = Some("orders.RemovedContext".into());
    let removed = fixture.view(&options);
    assert_eq!(removed.focus, root.id);
    assert_eq!(removed.context, root.id);
}

#[test]
fn namespace_preview_excludes_unrelated_exports_and_already_visible_aliases() {
    let fixture = GraphFixture::small();
    let initial = fixture.view(&options(&["sales"]));
    assert!(initial.namespace_metrics["sales"].additions.is_empty());
    assert_eq!(
        labels(&initial.namespace_metrics["finance"].additions),
        ["cost"]
    );
    assert!(initial.namespace_metrics["raw"].additions.is_empty());
    let expanded = fixture.view(&options(&["sales", "finance"]));
    assert_eq!(
        expanded.drawing.edges.len() - initial.drawing.edges.len(),
        1
    );
    assert!(expanded.namespace_metrics["finance"].additions.is_empty());
}

#[test]
fn namespace_preview_obeys_focus_direction_search_and_newly_reachable_edges() {
    let fixture = GraphFixture::small();
    let mut options = options(&["sales"]);
    let initial = fixture.view(&options);
    assert_eq!(
        labels(&initial.namespace_metrics["route"].additions),
        ["attach"]
    );
    options.depth = 2;
    assert_eq!(
        labels(&fixture.view(&options).namespace_metrics["route"].additions),
        ["attach", "detail"]
    );
    options.query = "amount".into();
    assert!(fixture.view(&options).namespace_metrics["finance"]
        .additions
        .is_empty());
    options.query.clear();
    options.direction = "in".into();
    assert!(fixture.view(&options).namespace_metrics["finance"]
        .additions
        .is_empty());
    options.focus_link = Some(fixture.node("orders.Money").link.clone());
    assert_eq!(
        labels(&fixture.view(&options).namespace_metrics["finance"].additions),
        ["cost"]
    );
    options.focus_link = Some(fixture.node("orders.Remote").link.clone());
    options.direction = "out".into();
    assert_eq!(
        labels(&fixture.view(&options).namespace_metrics["raw"].additions),
        ["remote_cost"]
    );
}

#[test]
fn namespace_graph_counts_only_drawn_edges_under_the_selected_alias() {
    let fixture = GraphFixture::small();
    let first = fixture.view(&options(&["sales", "finance"]));
    assert_eq!(
        labels(&first.namespace_metrics["sales"].visible),
        ["amount"]
    );
    assert_eq!(
        labels(&first.namespace_metrics["finance"].visible),
        ["cost"]
    );
    assert_eq!(first.namespace_tree_counts["sales/sales.lua"], 1);
    assert_eq!(first.namespace_tree_counts["finance/finance.lua"], 1);
    assert_eq!(first.namespace_tree_counts["raw/raw.lua"], 0);

    let second = fixture.view(&options(&["finance"]));
    assert_eq!(
        labels(&second.namespace_metrics["finance"].visible),
        ["alias", "cost"]
    );
    assert!(second.namespace_metrics["sales"].additions.is_empty());
    assert_eq!(second.namespace_tree_counts["sales/sales.lua"], 0);
    assert_eq!(second.namespace_tree_counts["finance/finance.lua"], 2);
}

#[test]
fn namespace_alias_group_keeps_the_chosen_object_address() {
    let fixture = GraphFixture::small();
    let mut identities = HashSet::new();
    for (first, second, name) in [
        ("sales", "finance", "amount"),
        ("finance", "sales", "alias"),
    ] {
        let selected = fixture.view(&options(&[first, second]));
        let aliases: Vec<_> = selected
            .drawing
            .edges
            .iter()
            .filter(|edge| matches!(edge.link.name.as_str(), "amount" | "alias"))
            .collect();
        let [edge] = aliases.as_slice() else {
            panic!("expected exactly one alias of the object");
        };
        let saved = edge.link.saved.as_ref().unwrap();
        assert!(saved.domain.is_none());
        assert_eq!(saved.namespace, first);
        assert_eq!(saved.name, name);
        assert_eq!(edge.url, Some(format!("{}?inspect=1", saved.url())));
        assert_eq!(edge.link.identity(), saved.cell);
        identities.insert(edge.identity());
    }
    assert_eq!(identities.len(), 1);
}

#[test]
fn wide_graph_keeps_focused_fields_and_caps_namespace_preview_at_the_drawn_edges() {
    let saved = Saved::new();
    let (root, source) = saved.dimension("wide", "Root", "lua/wide/schema.lua");
    let metrics: Vec<_> = (0..50)
        .map(|index| {
            let name = format!("field_{index:02}");
            let (target, dtype) =
                saved.dimension("wide", &format!("Type{index:02}"), "lua/wide/schema.lua");
            let cell = saved.metric(&name, &source, &dtype);
            (
                saved.bind("fields", &name, "lua/wide/fields.lua", &cell),
                target,
            )
        })
        .collect();
    saved.publish();
    let mut document = saved.document(&root);
    for (metric, target) in metrics {
        let mut metric = saved.document(&metric);
        metric.types[0].path = saved.document(&target).link.path;
        document.metrics.push(metric);
    }
    let mut graph = graph::merge(&document, "", &Graph::default(), None, None);
    let make_view = |graph: &Graph, order| view(graph, &document, &options(order));
    graph.namespaces = vec![space(
        "fields",
        document
            .metrics
            .iter()
            .take(22)
            .map(|m| entry(&m.link))
            .collect(),
    )];
    let mut narrow = graph.clone();
    narrow.edges.truncate(22);
    assert_eq!(make_view(&narrow, &["fields"]).drawing.edges.len(), 22);
    assert_eq!(
        make_view(&narrow, &[]).namespace_metrics["fields"]
            .additions
            .len(),
        22
    );

    graph.namespaces = vec![space(
        "fields",
        document.metrics.iter().map(|m| entry(&m.link)).collect(),
    )];
    let rendered = make_view(&graph, &["fields"]);
    let preview = make_view(&graph, &[]);
    assert_eq!(rendered.drawing.edges.len(), 40);
    assert!(rendered.drawing.omitted > 0);
    assert_eq!(
        labels(&preview.namespace_metrics["fields"].additions),
        labels(&rendered.drawing.edges)
    );
    assert_eq!(
        preview.namespace_tree_counts["fields/fields.lua"],
        rendered.drawing.edges.len()
    );
}

#[test]
fn namespace_edges_reorder_aliases_keep_hover_names_and_qualify_conflicts_on_the_same_source() {
    let fixture = GraphFixture::small();
    let mut edges = fixture.graph.edges.clone();
    let cost = edges
        .iter_mut()
        .find(|edge| edge.link.name == "cost")
        .unwrap();
    cost.link.exports[0].name = "alias".into();
    let finance = views::namespace_edges(&edges, &strings(&["finance", "sales"]));
    assert_eq!(labels(&finance), ["finance.alias", "finance.cost"]);
    let amount = finance
        .iter()
        .find(|edge| edge.link.label() == "finance.alias")
        .unwrap();
    assert_eq!(
        amount
            .link
            .name_aliases
            .as_ref()
            .unwrap()
            .iter()
            .map(|alias| alias.identity())
            .collect::<Vec<_>>(),
        ["finance.alias", "sales.amount"]
    );
    let sales = views::namespace_edges(&edges, &strings(&["sales", "finance"]));
    assert_eq!(labels(&sales), ["alias", "amount"]);
    assert!(views::namespace_edges(&edges, &[]).is_empty());
    assert_eq!(
        fixture
            .graph
            .edges
            .iter()
            .find(|edge| edge.link.name == "amount")
            .unwrap()
            .link
            .display_name,
        None
    );
}

#[test]
fn namespace_edges_keep_same_named_metrics_on_different_sources_separate() {
    let fixture = GraphFixture::small();
    let mut edges = fixture.graph.edges.clone();
    for edge in &mut edges {
        if matches!(edge.link.name.as_str(), "cost" | "remote_cost") {
            edge.link.exports[0].name = "cost".into();
        }
    }
    let selected = views::namespace_edges(&edges, &strings(&["finance", "raw"]));
    let costs: Vec<_> = selected
        .iter()
        .filter(|e| e.link.label() == "cost")
        .collect();
    assert_eq!(costs.len(), 2);
    assert_ne!(costs[0].source, costs[1].source);
    assert_ne!(costs[0].identity(), costs[1].identity());
}

#[test]
fn namespace_tree_nests_metrics_by_file_and_deduplicates_aliases_across_exports() {
    let fixture = GraphFixture::small();
    let amount = fixture
        .root
        .metrics
        .iter()
        .find(|m| m.link.name == "amount")
        .unwrap();
    let alias = fixture
        .root
        .metrics
        .iter()
        .find(|m| m.link.name == "alias")
        .unwrap();
    let cost = fixture
        .root
        .metrics
        .iter()
        .find(|m| m.link.name == "cost")
        .unwrap();
    let mut domain = entry(&fixture.root.link);
    domain.definition.as_mut().unwrap().path = "lua/shop/semantic/analysis/orders.lua".into();
    domain.metrics = vec![entry(&alias.link), entry(&cost.link)];
    let callable = Entry {
        kind: Some("function".into()),
        name: "report".into(),
        path: Some("analysis.report".into()),
        definition: Some(Definition {
            path: "lua/shop/semantic/analysis/report.lua".into(),
            line: 2,
        }),
        ..Entry::default()
    };
    let mut alias_elsewhere = entry(&alias.link);
    alias_elsewhere.export_definition = Some(Definition {
        path: "lua/shop/semantic/analysis/alias.lua".into(),
        line: 5,
    });
    let analysis = space("analysis", vec![domain, callable, alias_elsewhere]);
    let sales = space("sales", vec![entry(&amount.link)]);
    let nav = Navigation::new(&[analysis.clone(), sales], &strings(&["sales"]));
    assert_eq!(nav.counts["analysis"].metric_count, 2);
    assert_eq!(nav.counts["analysis"].hidden_metric_count, 1);
    assert_eq!(nav.counts["analysis"].function_count, 1);
    assert_eq!(nav.counts["analysis"].hidden_function_count, 1);

    let drawn = std::collections::BTreeSet::from([amount.link.identity()]);
    let tree = navigation::tree(&analysis, &nav.visible, Some(&drawn));
    let [folder] = tree.as_slice() else {
        panic!("expected one analysis folder")
    };
    assert_eq!(folder.name, "analysis");
    assert_eq!(folder.counts.metric_count, 2);
    assert_eq!(folder.counts.hidden_metric_count, 1);
    assert_eq!(folder.counts.graph_metric_count, Some(1));
    assert_eq!(
        folder
            .children
            .iter()
            .map(|child| child.name.as_str())
            .collect::<Vec<_>>(),
        ["alias.lua", "orders.lua", "report.lua"]
    );
    assert_eq!(folder.children[0].counts.hidden_metric_count, 0);
    assert_eq!(folder.children[1].children[0].name, "Orders");
    assert_eq!(folder.children[1].children[0].children.len(), 2);
}

#[test]
fn namespace_navigation_keeps_custom_and_unspecified_sources_once_and_imports_only_selected_members(
) {
    let fixture = GraphFixture::small();
    let mut full = fixture.graph.namespaces.clone();
    let mut custom = full[0].clone();
    custom.name = "custom".into();
    custom.exports[0].definition = None;
    full.push(custom);
    let navigation = Navigation::new(&full, &strings(&["sales"]));
    assert_eq!(navigation.trees.len(), full.len());
    let [file] = navigation.trees["custom"].as_slice() else {
        panic!("expected one file entry")
    };
    assert!(file.source.is_none());
    assert_eq!(file.children.len(), 1);
    assert_eq!(navigation.counts["custom"].hidden_metric_count, 0);
    assert_eq!(navigation.counts["finance"].hidden_metric_count, 1);
    assert_eq!(navigation.visible.metrics.len(), 1);
    assert_eq!(
        Navigation::new(&full, &strings(&["sales", "finance"])).counts["finance"]
            .hidden_metric_count,
        0
    );
}

struct TypeFixture {
    nodes: Vec<Node>,
    item: Document,
    alias: Document,
    other: Document,
    grouped: Document,
}

impl TypeFixture {
    fn new() -> Self {
        let saved = Saved::new();
        let (item, _) = saved.dimension("base", "Item", "lua/shop/base/items.lua");
        let cell: CellId = item.cell.parse().unwrap();
        let alias = saved.bind(
            "summary",
            "SelectedItems",
            "lua/shop/summary/items.lua",
            &cell,
        );
        let group = saved.bind(
            "summary",
            "FirstReading",
            "lua/shop/summary/group.lua",
            &cell,
        );
        let (other, _) = saved.dimension("other", "Item", "lua/shop/other/items.lua");
        saved.publish();
        let item = saved.document(&item);
        let alias = saved.document(&alias);
        let mut grouped = saved.document(&group);
        // This name is part of the declarations catalogue, but it is not
        // a declaration of the grouping key type itself.
        grouped.link.type_alias = Some(false);
        let other = saved.document(&other);
        let nodes = vec![
            declaration_node(&[&item, &alias, &grouped]),
            declaration_node(&[&other]),
        ];
        Self {
            nodes,
            item,
            alias,
            other,
            grouped,
        }
    }

    fn visibility(&self, order: Option<&[&str]>, disabled: &[&str]) -> Visibility {
        let order = order.map(strings);
        Visibility::new(
            &self.nodes,
            order.as_deref(),
            &strings(disabled).into_iter().collect(),
        )
    }
}

#[test]
fn saved_type_aliases_follow_namespace_order_qualify_names_and_preserve_hover_aliases() {
    let types = TypeFixture::new();
    let names = types.visibility(Some(&["base", "summary", "other"]), &[]);
    assert_eq!(
        names.resolve(&types.item.link).candidates[0].name,
        "base.Item"
    );
    assert_eq!(
        names.resolve(&types.other.link).candidates[0].name,
        "other.Item"
    );
    let reordered = types.visibility(Some(&["summary", "base", "other"]), &[]);
    let candidates = reordered.resolve(&types.item.link).candidates;
    assert_eq!(candidates[0].name, "SelectedItems");
    assert_eq!(candidates[0].name_aliases.as_ref().unwrap().len(), 2);
    assert_eq!(
        reordered.resolve(&types.other.link).candidates[0].name,
        "Item"
    );
}

#[test]
fn saved_group_result_name_stays_in_declaration_navigation_without_labeling_its_key_type() {
    let types = TypeFixture::new();
    let names = types.visibility(Some(&["summary", "base"]), &[]);
    let candidates = names.resolve(&types.grouped.link).candidates;
    assert_eq!(candidates[0].name, "SelectedItems");
    assert!(candidates[0]
        .name_aliases
        .as_ref()
        .unwrap()
        .iter()
        .all(|alias| alias.name != "FirstReading"));
    let catalogue = &names.declarations[&types.item.link.identity()];
    assert!(catalogue
        .iter()
        .any(|entry| entry.path == types.grouped.link.path));
    let mut only_group = types.nodes.clone();
    only_group[0]
        .declarations
        .retain(|link| link.path == types.grouped.link.path);
    let by_group = Visibility::new(&only_group, Some(&strings(&["summary"])), &HashSet::new());
    assert!(by_group.resolve(&types.grouped.link).candidates.is_empty());
}

#[test]
fn saved_type_resolution_uses_enabled_files_keeps_aliases_and_shares_ambiguity_choices() {
    let types = TypeFixture::new();
    let all = types.visibility(None, &[]);
    let expected = ["base.Item", "other.Item", "summary.SelectedItems"];
    for link in [&types.item.link, &types.alias.link, &types.other.link] {
        let resolution = all.resolve(link);
        assert!(resolution.conflict);
        assert_eq!(
            resolution
                .candidates
                .iter()
                .map(|link| link.path.as_deref().unwrap())
                .collect::<Vec<_>>(),
            expected
        );
    }
    let unknown = Link {
        name: "Item".into(),
        path: Some("metrics.Item".into()),
        ..Link::default()
    };
    assert!(!all.resolve(&unknown).known);
    let equal = types.visibility(None, &["lua/shop/other/items.lua"]);
    let both = equal.resolve(&types.item.link);
    assert_eq!(both.candidates.len(), 2);
    assert!(!both.conflict);
    let alias_only = types.visibility(
        None,
        &["lua/shop/base/items.lua", "lua/shop/other/items.lua"],
    );
    assert_eq!(
        alias_only.resolve(&types.item.link).candidates[0].path,
        types.alias.link.path
    );
    let disabled = types.visibility(
        None,
        &[
            "lua/shop/base/items.lua",
            "lua/shop/other/items.lua",
            "lua/shop/summary/items.lua",
        ],
    );
    assert!(disabled.resolve(&types.item.link).candidates.is_empty());
}

#[test]
fn missing_namespaces_cover_inclusion_endpoints_without_suggesting_every_alias() {
    let saved = Saved::new();
    let (item, _) = saved.dimension("combined", "Item", "lua/shop/item.lua");
    let (number, _) = saved.dimension("raw", "Number", "lua/shop/types.lua");
    let (other, _) = saved.dimension("raw", "Other", "lua/shop/types.lua");
    let alias_number = saved.bind(
        "primary",
        "Price",
        "lua/shop/primary.lua",
        &number.cell.parse().unwrap(),
    );
    let alias_other = saved.bind(
        "secondary",
        "Weight",
        "lua/shop/secondary.lua",
        &other.cell.parse().unwrap(),
    );
    saved.publish();
    let item = saved.document(&item);
    let number = saved.document(&number);
    let other = saved.document(&other);
    let alias_number = saved.document(&alias_number);
    let alias_other = saved.document(&alias_other);
    let nodes = [
        declaration_node(&[&item]),
        declaration_node(&[&number, &alias_number]),
        declaration_node(&[&other, &alias_other]),
    ];
    let edges = nodes[1..]
        .iter()
        .map(|node| Edge {
            source: nodes[0].id.clone(),
            target: node.id.clone(),
            ..Edge::default()
        })
        .collect::<Vec<_>>();
    let available = strings(&["combined", "raw", "primary", "secondary"]);
    assert_eq!(
        visibility::missing(&nodes, &edges, &strings(&["combined"]), &available),
        ["raw"]
    );
    assert_eq!(
        visibility::missing(&nodes, &edges, &[], &available),
        ["raw", "combined"]
    );
    assert!(
        visibility::missing(&nodes, &edges, &strings(&["combined", "raw"]), &available).is_empty()
    );
}
