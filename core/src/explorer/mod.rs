//! Explorer views are built from saved inspection documents.
mod budget;
mod graph;
pub(crate) mod model;
mod navigation;
pub(crate) mod type_ids;
mod views;
pub use views::Options;
mod visibility;
use crate::CoreError;
use model::*;
use serde_json::{json, Value};
use std::hash::{Hash, Hasher};
fn key(v: &Value) -> String {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    v.to_string().hash(&mut hash);
    format!("{:016x}", hash.finish())
}
pub(crate) fn open(
    mut doc: Document,
    snapshot: &str,
    version: &str,
    url: Option<String>,
    options: Option<Options>,
) -> Result<Value, CoreError> {
    doc.strip_catalog();
    let graph = graph::merge(&doc, snapshot, &Graph::default(), None, url);
    let mut opened = json!({"version":version,"root":graph.root,"document":doc,
        "resource":{"version":version,"namespaces":graph.namespaces}});
    if let Some(mut options) = options {
        options.validate()?;
        options.order.get_or_insert_with(Vec::new);
        let scope_key = key(&json!([options.order, options.disabled]));
        let order = options.order.as_deref().unwrap_or(&[]);
        let navigation_id = format!("{}:{}", version, key(&json!(order)));
        let navigation = std::rc::Rc::new(navigation::Navigation::new(&graph.namespaces, order));
        let disabled = options
            .disabled
            .iter()
            .map(|path| source_path(path))
            .collect();
        let scope = views::Scoped::with_navigation(
            scope_key.clone(),
            &graph,
            &doc,
            options.order.as_deref(),
            &disabled,
            navigation,
        );
        let mut view = json!(views::view(&graph, &scope, &options));
        view["version"] = json!(version);
        view["scopeId"] = json!(scope_key);
        view["scope"] = scope.payload();
        view["navigationId"] = json!(navigation_id);
        opened["view"] = view;
    }
    budget::apply(&mut opened)?;
    Ok(opened)
}

#[cfg(test)]
mod saved_view_tests {
    use super::*;

    fn saved_view(document: Value) -> Value {
        open(
            serde_json::from_value(document).unwrap(),
            "/c/saved",
            "42",
            Some("/c/saved?inspect=1".into()),
            Some(serde_json::from_value(json!({"kind": "graph"})).unwrap()),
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
            let opened = open(
                serde_json::from_value(document.clone()).unwrap(),
                "/c/saved",
                "42",
                None,
                Some(options),
            )
            .unwrap();
            assert_eq!(node(&opened, &opened["view"]["focus"])["name"], expected);
            assert_eq!(opened["view"]["context"], opened["view"]["focus"]);
        }
    }
}
