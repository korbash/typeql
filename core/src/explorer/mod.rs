//! Explorer views are built from saved inspection documents.
mod budget;
mod graph;
pub(crate) mod model;
mod navigation;
mod request;
pub(crate) mod type_ids;
mod views;
pub use request::ExplorerRead;
pub use views::Options;
mod visibility;
use crate::CoreError;
use model::*;
use serde_json::{json, Value};
use std::collections::HashSet;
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

pub(crate) fn read(request: ExplorerRead) -> Result<Value, CoreError> {
    use ExplorerRead::*;
    match request {
        NamespaceVisibility {
            namespaces,
            enabled,
        } => {
            let nav = navigation::Navigation::from_spaces(&namespaces, &enabled);
            Ok(json!({"visible":nav.visible,"counts":nav.counts}))
        }
        NamespaceTree {
            namespace,
            visible,
            graph_metrics,
            query,
        } => Ok(json!(navigation::namespace_tree(
            &namespace,
            &visible,
            graph_metrics.as_ref(),
            &query
        ))),
        Resource { .. } | Navigation { .. } => {
            Err("Explorer requires a saved Name, Cell or returned dimension".into())
        }
        // Fixture operations exercise exactly the production algorithms through
        // the native boundary, without shipping a JS semantic implementation.
        FixtureView {
            document: doc,
            graph: original,
            options,
            object_url,
            reference,
            document_url,
            known_scope,
        } => {
            let graph = graph::merge(
                &doc,
                &object_url,
                &original,
                reference.as_deref(),
                document_url,
            );
            options.validate()?;
            let disabled = options.disabled.iter().map(|p| source_path(p)).collect();
            let scope_key = key(&json!([options.order, options.disabled]));
            let scope = views::Scoped::new(
                scope_key.clone(),
                &graph,
                &doc,
                options.order.as_deref(),
                &disabled,
            );
            let mut view = json!(views::view(&graph, &scope, &options));
            view["version"] = json!("fixture");
            view["scopeId"] = json!(scope_key);
            if known_scope.as_deref() != Some(scope_key.as_str()) {
                view["scope"] = scope.payload();
            }
            Ok(view)
        }
        Resolve {
            nodes,
            order,
            disabled,
            link,
            all_declarations,
        } => {
            let v = visibility::Visibility::new(&nodes, order.as_deref(), &disabled);
            let mut r = v.resolve(&link);
            if all_declarations {
                r.candidates = v
                    .id(&link)
                    .and_then(|id| v.declarations.get(id))
                    .cloned()
                    .unwrap_or_default();
            }
            Ok(json!(r))
        }
        Missing {
            nodes,
            edges,
            enabled,
            available,
        } => Ok(json!(visibility::missing(
            &nodes, &edges, &enabled, &available
        ))),
        Names { items, order } => Ok(json!(visibility::names(
            &items,
            &order,
            |l| l
                .extra
                .get("__identity")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| l.identity()),
            |l| l
                .extra
                .get("__scope")
                .and_then(Value::as_str)
                .unwrap_or("")
                .into()
        ))),
        Drawing {
            mut graph,
            order,
            options,
        } => {
            if let Some(order) = order {
                graph.edges = views::namespace_edges(&graph.edges, &order);
            }
            graph.edges.retain(|e| {
                format!(
                    "{} {}",
                    e.link.label(),
                    e.link.description.as_deref().unwrap_or("")
                )
                .to_lowercase()
                .contains(&options.query.trim().to_lowercase())
            });
            Ok(json!(views::drawing(
                &graph,
                &graph::Adjacency::new(&graph.edges),
                options.focus.as_deref().unwrap_or(&graph.root),
                options.depth,
                &options.direction
            )))
        }
        NamespaceMetrics {
            mut graph,
            options,
            names,
        } => {
            graph.namespaces = names.into_iter().map(|name| json!({"name":name})).collect();
            let scope = views::Scoped::new(
                "fixture".into(),
                &graph,
                &Document::default(),
                options.order.as_deref(),
                &HashSet::new(),
            );
            Ok(json!(
                views::view(&graph, &scope, &options).namespace_metrics
            ))
        }
    }
}
