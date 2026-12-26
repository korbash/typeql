//! Explorer views are built from saved inspection documents.
mod budget;
mod graph;
pub(crate) use graph::saved_url;
pub(crate) mod model;
mod navigation;
pub(crate) mod type_ids;
mod views;
pub use views::Options;
#[cfg(test)]
mod tests;
mod visibility;
use crate::CoreError;
use model::*;
use serde::Serialize;
use std::hash::{Hash, Hasher};

fn key(value: &impl Hash) -> String {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hash);
    format!("{:016x}", hash.finish())
}

#[derive(Serialize)]
pub struct ExplorerDocument {
    version: String,
    root: String,
    document: RootDocument,
    resource: Resource,
    #[serde(skip_serializing_if = "Option::is_none")]
    view: Option<ViewPacket>,
    #[serde(skip_serializing_if = "Option::is_none")]
    truncation: Option<budget::Truncation>,
}

#[derive(Serialize)]
struct RootDocument {
    #[serde(flatten)]
    document: Document,
    generation: String,
}

#[derive(Serialize)]
struct Resource {
    version: String,
    namespaces: Vec<navigation::Space>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ViewPacket {
    #[serde(flatten)]
    view: views::View,
    version: String,
    scope_id: String,
    scope: views::ScopePayload,
    navigation_id: String,
}

pub(crate) fn document_graph(doc: &Document, snapshot: &str, url: Option<String>) -> Graph {
    graph::merge(doc, snapshot, &Graph::default(), None, url)
}

#[cfg(test)]
pub(crate) fn open(
    doc: Document,
    snapshot: &str,
    version: &str,
    url: Option<String>,
    options: Option<Options>,
) -> Result<ExplorerDocument, CoreError> {
    let graph = document_graph(&doc, snapshot, url);
    open_graph(doc, graph, version, options)
}

pub(crate) fn open_graph(
    doc: Document,
    graph: Graph,
    version: &str,
    options: Option<Options>,
) -> Result<ExplorerDocument, CoreError> {
    let view = options
        .map(|mut options| -> Result<ViewPacket, CoreError> {
            options.validate()?;
            let order = options.order.get_or_insert_with(Vec::new);
            let scope_id = key(&(order.as_slice(), &options.disabled));
            let navigation_id = format!("{version}:{}", key(order));
            let navigation =
                std::rc::Rc::new(navigation::Navigation::new(&graph.namespaces, order));
            let disabled = options
                .disabled
                .iter()
                .map(|path| source_path(path))
                .collect();
            let scope = views::Scoped::with_navigation(
                scope_id.clone(),
                &graph,
                &doc,
                options.order.as_deref(),
                &disabled,
                navigation,
            );
            Ok(ViewPacket {
                view: views::view(&graph, &scope, &options),
                version: version.into(),
                scope_id,
                scope: scope.into_payload(),
                navigation_id,
            })
        })
        .transpose()?;
    let mut packet = ExplorerDocument {
        version: version.into(),
        root: graph.root,
        document: RootDocument {
            document: doc,
            generation: version.into(),
        },
        resource: Resource {
            version: version.into(),
            namespaces: graph.namespaces,
        },
        view,
        truncation: None,
    };
    budget::apply(&mut packet)?;
    Ok(packet)
}

#[cfg(test)]
mod saved_view_tests {
    use super::*;
    use serde_json::{json, Value};

    fn saved_view(document: Value) -> Value {
        serde_json::to_value(
            open(
                serde_json::from_value(document).unwrap(),
                "/c/saved",
                "42",
                Some("/c/saved?inspect=1".into()),
                Some(serde_json::from_value(json!({"kind": "graph"})).unwrap()),
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn node<'a>(opened: &'a Value, id: &Value) -> &'a Value {
        opened["view"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| &node["id"] == id)
            .unwrap()
    }

    #[test]
    fn selected_document_is_graph_root_instead_of_its_parent_context() {
        let opened = saved_view(json!({
            "name": "Selected", "path": "report.Selected", "kind": "dimension",
            "types": [{"name": "Selected", "path": "report.Selected"}],
            "references": {"parent": {
                "name": "Parent", "path": "base.Parent", "kind": "dimension",
                "types": [{"name": "Parent", "path": "base.Parent"}]
            }}
        }));
        assert_eq!(node(&opened, &opened["root"])["name"], "Selected");
        assert_eq!(opened["view"]["root"], opened["root"]);
        assert_eq!(opened["view"]["focus"], opened["root"]);
    }

    #[test]
    fn canonical_snapshot_keeps_applications_of_partial_metrics() {
        let opened = saved_view(json!({
            "name": "Users", "path": "base.Users", "kind": "dimension",
            "types": [{"name": "Users", "path": "base.Users"}],
            "metrics": [{
                "name": "value", "kind": "metric", "applicability": "partial",
                "nullable": true, "source": {"name": "Bots", "path": "base.Bots"},
                "types": [{"name": "String", "path": "types.String"}]
            }]
        }));
        let edges = opened["view"]["edges"].as_array().unwrap();
        let [edge] = edges.as_slice() else {
            panic!("expected a single application: {edges:?}");
        };
        assert_eq!(edge["name"], "value");
        assert_eq!(edge["source"], opened["root"]);
        assert_eq!(node(&opened, &edge["target"])["name"], "String");
        assert_eq!(edge["applicability"], "partial");
        assert_eq!(edge["nullable"], true);
    }

    #[test]
    fn saved_edges_use_the_selected_metric_address_or_have_no_link() {
        let metric = typeql_protocol::protocol::SavedAddress {
            namespace: "shop".into(),
            name: "amount".into(),
            domain: Some("a".repeat(64)),
            cell: "b".repeat(64),
        };
        let doc = json!({
            "name": "Deal", "kind": "dimension",
            "saved": {"namespace": "shop", "name": "Deal", "cell": "a".repeat(64)},
            "types": [{"name": "Deal"}],
            "metrics": [
                {"name": "value", "kind": "metric", "saved": metric, "semanticId": metric.cell,
                 "types": [{"name": "Number"}]},
                {"name": "base", "kind": "metric", "saved": metric, "semanticId": metric.cell,
                 "types": [{"name": "Number"}]},
                {"name": "other", "kind": "metric", "semanticId": metric.cell,
                 "saved": {"namespace": "shop", "name": "other", "cell": metric.cell, "domain": metric.domain},
                 "types": [{"name": "Number"}]},
                {"name": "local", "kind": "metric", "types": [{"name": "String"}]}
            ]
        });
        let options = serde_json::from_value(json!({"kind": "graph", "order": []})).unwrap();
        let opened = serde_json::to_value(
            open(
                serde_json::from_value(doc).unwrap(),
                "/c/root",
                "42",
                None,
                Some(options),
            )
            .unwrap(),
        )
        .unwrap();
        let edges = opened["view"]["edges"].as_array().unwrap();
        let metrics = opened["view"]["scope"]["document"]["metrics"]
            .as_array()
            .unwrap();
        assert_eq!(metrics.len(), 4);
        assert_eq!(edges.len(), 4);
        let other = metrics.iter().find(|l| l["name"] == "other").unwrap();
        assert_eq!(other["saved"]["name"], "other");
        let named = edges.iter().find(|edge| edge["name"] == "value").unwrap();
        let local = edges.iter().find(|edge| edge["name"] == "local").unwrap();
        assert_eq!(named["url"], format!("{}?inspect=1", metric.url()));
        assert!(node(&opened, &named["target"]).get("url").is_none());
        assert!(local.get("url").is_none());
    }

    #[test]
    fn reopen_restores_declaration_focus_and_falls_back_when_removed() {
        let document = json!({
            "name": "Parent", "path": "base.Parent", "kind": "dimension",
            "types": [{"name": "Parent", "path": "base.Parent"}],
            "metrics": [{
                "name": "child", "kind": "metric",
                "types": [{"name": "Child", "path": "base.Child"}]
            }]
        });
        for (path, expected) in [("base.Child", "Child"), ("base.Removed", "Parent")] {
            let options = serde_json::from_value(json!({
                "focus": "outdated-node",
                "focusLink": {"name": "Child", "path": path},
                "context": "outdated-context",
                "contextLink": {"name": "Child", "path": path}
            }))
            .unwrap();
            let opened = serde_json::to_value(
                open(
                    serde_json::from_value(document.clone()).unwrap(),
                    "/c/saved",
                    "42",
                    None,
                    Some(options),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(node(&opened, &opened["view"]["focus"])["name"], expected);
            assert_eq!(opened["view"]["context"], opened["view"]["focus"]);
        }
    }
}
