//! One Explorer model per CoreContext. Scope and view caches are tied to its
//! generation; local expressions belong to a bounded session in that generation.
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
#[cfg(test)]
use crate::semantic_plan::Type;
use crate::CoreError;
use model::*;
#[cfg(test)]
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(test)]
use std::collections::HashMap;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
#[derive(Clone, Deserialize, Serialize)]
#[cfg(test)]
struct Dimension<T> {
    #[serde(rename = "type")]
    dtype: T,
    link: Link,
    #[serde(default)]
    rank: usize,
}
#[derive(Clone, Deserialize, Serialize)]
#[cfg(test)]
struct Declaration<T> {
    domain: T,
    result: T,
    link: Link,
}
#[derive(Clone, Default, Deserialize, Serialize)]
#[cfg(test)]
struct Registration<T> {
    #[serde(default)]
    dimensions: Vec<Dimension<T>>,
    #[serde(default)]
    declarations: Vec<Declaration<T>>,
    #[serde(default)]
    aliases: HashMap<String, T>,
    #[serde(default)]
    namespaces: Vec<Value>,
}
#[cfg(test)]
impl Registration<String> {
    fn decode(self) -> Result<Registration<Type>, CoreError> {
        let dimensions = self
            .dimensions
            .into_iter()
            .map(|entry| {
                Ok(Dimension {
                    dtype: type_ids::decode(&entry.dtype)?,
                    link: entry.link,
                    rank: entry.rank,
                })
            })
            .collect::<Result<_, CoreError>>()?;
        let declarations = self
            .declarations
            .into_iter()
            .map(|entry| {
                Ok(Declaration {
                    domain: type_ids::decode(&entry.domain)?,
                    result: type_ids::decode(&entry.result)?,
                    link: entry.link,
                })
            })
            .collect::<Result<_, CoreError>>()?;
        let aliases = self
            .aliases
            .into_iter()
            .filter_map(|(name, key)| Some((name, type_ids::decode(&key).ok()?)))
            .collect();
        Ok(Registration {
            dimensions,
            declarations,
            aliases,
            namespaces: self.namespaces,
        })
    }
}

#[derive(Clone, Default)]
pub(crate) struct Store {
    #[cfg(test)]
    signature: String,
    version: String,
    graph: Graph,
}
/// Publication retains an immutable graph in O(1). A writer forks it only
/// when it actually changes the graph, independently of database readers.
#[derive(Clone, Default)]
pub(crate) struct State {
    published: std::sync::Arc<Store>,
    #[cfg(test)]
    pending: Option<(String, Registration<Type>)>,
}
impl State {
    /// Request-local logical inspection uses the pinned saved revision.
    pub(crate) fn for_revision(version: String) -> Self {
        Self {
            published: std::sync::Arc::new(Store {
                version,
                ..Store::default()
            }),
            #[cfg(test)]
            pending: None,
        }
    }
    pub(crate) fn snapshot(&self) -> Option<std::sync::Arc<Store>> {
        (!self.published.version.is_empty()).then(|| self.published.clone())
    }
    pub(crate) fn from_snapshot(snapshot: std::sync::Arc<Store>) -> Self {
        Self {
            published: snapshot,
            #[cfg(test)]
            pending: None,
        }
    }
}
impl std::ops::Deref for State {
    type Target = Store;
    fn deref(&self) -> &Store {
        &self.published
    }
}
impl std::ops::DerefMut for State {
    fn deref_mut(&mut self) -> &mut Store {
        std::sync::Arc::make_mut(&mut self.published)
    }
}
impl Store {
    fn navigation(&self, order: &[String]) -> (String, std::rc::Rc<navigation::Navigation>) {
        let id = format!("{}:{}", self.version, key(&json!(order)));
        let navigation =
            std::rc::Rc::new(navigation::Navigation::new(&self.graph.namespaces, order));
        (id, navigation)
    }
}
#[cfg(test)]
fn parse<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, crate::CoreError> {
    serde_json::from_value(v.clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid Explorer data: {e}")))
}
fn key(v: &Value) -> String {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    v.to_string().hash(&mut hash);
    format!("{:016x}", hash.finish())
}
#[cfg(test)]
fn generation() -> Result<String, crate::CoreError> {
    Ok(format!(
        "{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        }
    ))
}
pub(crate) fn open(
    mut doc: Document,
    graph_document: Option<Document>,
    snapshot: &str,
    reference: Option<&str>,
    url: Option<String>,
    options: Option<Options>,
) -> Result<Value, CoreError> {
    doc.strip_catalog();
    let doc = graph::enrich(&doc, graph_document.as_ref().unwrap_or(&doc));
    crate::context::with(|context| {
        let state = context.explorer.borrow();
        let graph = if graph_document.is_some() {
            graph::merge_current(&doc, snapshot, &state.graph, reference, url)
        } else {
            graph::merge(&doc, snapshot, &state.graph, reference, url)
        };
        let mut opened = json!({"version":state.version,"root":graph.root,"document":doc,
            "resource":{"version":state.version,"namespaces":state.graph.namespaces}});
        if let Some(mut options) = options {
            options.validate()?;
            if options.order.is_none() {
                options.order = Some(
                    state
                        .graph
                        .namespaces
                        .iter()
                        .filter_map(|ns| ns["name"].as_str().map(str::to_owned))
                        .collect(),
                );
            }
            let scope_key = key(&json!([options.order, options.disabled]));
            let (navigation_id, navigation) =
                state.navigation(options.order.as_deref().unwrap_or(&[]));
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
            view["version"] = json!(state.version);
            view["scopeId"] = json!(scope_key);
            view["scope"] = scope.payload();
            view["navigationId"] = json!(navigation_id);
            opened["view"] = view;
        }
        budget::apply(&mut opened)?;
        Ok(opened)
    })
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
        Navigation { order } => crate::context::with(|c| {
            let s = c.explorer.borrow();
            let (id, navigation) = s.navigation(&order);
            let mut result = navigation.payload();
            result["id"] = json!(id);
            result["version"] = json!(s.version);
            Ok(result)
        }),
        Resource {
            order,
            known_version,
            known_navigation,
        } => crate::context::with(|c| {
            let s = c.explorer.borrow();
            let order = order.unwrap_or_else(|| {
                s.graph
                    .namespaces
                    .iter()
                    .filter_map(|ns| ns["name"].as_str().map(str::to_owned))
                    .collect()
            });
            let (id, navigation) = s.navigation(&order);
            let mut result = json!({"version":s.version,"navigationId":id});
            if known_version.as_deref() != Some(s.version.as_str()) {
                result["namespaces"] = json!(s.graph.namespaces);
            }
            if known_navigation.as_deref() != Some(id.as_str()) {
                result["navigation"] = navigation.payload();
            }
            Ok(result)
        }),
        Graph => crate::context::with(|c| Ok(json!(c.explorer.borrow().graph))),
        Select {
            mut document,
            current,
            reference,
            member,
            dimension,
            component,
        } => {
            if let Some(current) = current {
                document = graph::enrich(&document, &current);
            }
            document.strip_catalog();
            Ok(json!(graph::select(
                &document,
                reference.as_deref(),
                member.as_deref(),
                dimension.as_deref(),
                component.as_deref()
            )?))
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
        Merge {
            document,
            object_url,
            graph,
            reference,
            document_url,
        } => Ok(json!(graph::merge(
            &document,
            &object_url,
            &graph,
            reference.as_deref(),
            document_url
        ))),
        Hierarchy {
            graph,
            edges,
            document,
        } => Ok(json!(graph::hierarchy(&graph, &edges, &document))),
        Groups { edges } => Ok(json!(graph::groups(&edges))),
        Counts { graph, focus } => Ok(json!(graph::counts(&graph, &focus))),
        Neighborhood {
            graph,
            focus,
            depth,
            direction,
        } => {
            let (nodes, edges, distance) =
                graph::Adjacency::new(&graph.edges).walk(&graph, &focus, depth, &direction);
            Ok(json!({"nodes":nodes,"edges":edges,"distance":distance}))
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
        NamespaceEdges { edges, order } => Ok(json!(views::namespace_edges(&edges, &order))),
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

#[cfg(test)]
fn register_fixture(request: &Value) -> Result<Value, CoreError> {
    match request["method"].as_str().unwrap_or("") {
        "invalidate" => crate::context::with(|c| {
            *c.explorer.borrow_mut() = State::default();
            Ok(json!(true))
        }),
        "prepare" => {
            let mut data: Registration<String> = parse(&request["registration"])?;
            data.dimensions
                .sort_by(|a, b| a.rank.cmp(&b.rank).then(a.link.path.cmp(&b.link.path)));
            data.declarations
                .sort_by(|a, b| a.link.path.cmp(&b.link.path));
            let signature = key(&json!(data));
            crate::context::with(|c| -> Result<Option<Value>, crate::CoreError> {
                let store = c.explorer.borrow();
                if store.signature == signature && store.pending.is_none() {
                    Ok(Some(json!({"ready":true,"version":store.version})))
                } else {
                    Ok(None)
                }
            })?
            .map(Ok)
            .unwrap_or_else(|| {
                let data = data.decode()?;
                let mut roots = Vec::new();
                let mut paths = HashMap::new();
                for d in &data.dimensions {
                    roots.push(d.dtype.clone());
                    if let Some(path) = &d.link.path {
                        paths.entry(d.dtype.clone()).or_insert_with(|| path.clone());
                    }
                }
                for d in &data.declarations {
                    roots.extend([d.domain.clone(), d.result.clone()]);
                }
                let topology = graph::graph_nodes(&roots, &paths)?;
                let nodes = topology
                    .nodes
                    .iter()
                    .map(|(dtype, id)| {
                        Ok(json!({
                            "id": id, "type": type_ids::encode(dtype)?, "path": paths.get(dtype)
                        }))
                    })
                    .collect::<Result<Vec<_>, CoreError>>()?;
                let mapping = topology
                    .mapping
                    .into_iter()
                    .map(|(dtype, id)| Ok((type_ids::encode(&dtype)?, id)))
                    .collect::<Result<std::collections::BTreeMap<_, _>, CoreError>>()?;
                crate::context::with(|c| {
                    let mut s = c.explorer.borrow_mut();
                    s.pending = Some((signature, data));
                    Ok::<_, crate::CoreError>(())
                })?;
                Ok(json!({"nodes": nodes, "mapping": mapping}))
            })
        }
        "publish" => {
            let mut nodes: Vec<Node> = parse(&request["nodes"])?;
            let mapping = parse::<HashMap<String, String>>(&request["mapping"])?
                .into_iter()
                .filter_map(|(key, id)| Some((type_ids::decode(&key).ok()?, id)))
                .collect::<HashMap<_, _>>();
            let (signature, data) = crate::context::with(|c| {
                Ok::<_, crate::CoreError>(c.explorer.borrow_mut().pending.take())
            })?
            .ok_or("missing Explorer registration")?;
            let by_id: HashMap<_, _> = nodes
                .iter()
                .enumerate()
                .map(|(i, n)| (n.id.clone(), i))
                .collect();
            let mut aliases = HashMap::new();
            for d in &data.dimensions {
                let id = mapping.get(&d.dtype).ok_or("missing graph dimension")?;
                nodes[by_id[id]].declarations.push(d.link.clone());
                for path in d
                    .link
                    .path
                    .iter()
                    .chain(d.link.exports.iter().filter_map(|e| e.path.as_ref()))
                {
                    aliases.insert(path.clone(), id.clone());
                }
            }
            for (path, t) in &data.aliases {
                if let Some(id) = mapping.get(t) {
                    aliases.insert(path.clone(), id.clone());
                }
            }
            for (path, id) in &aliases {
                let n = &mut nodes[by_id[id]];
                if n.link.path.as_ref() != Some(path) {
                    n.aliases.push(path.clone());
                }
            }
            let canonical: HashMap<_, _> = aliases
                .iter()
                .filter_map(|(p, id)| {
                    nodes[by_id[id]]
                        .link
                        .path
                        .as_ref()
                        .map(|path| (p.clone(), path.clone()))
                })
                .collect();
            fn links(l: &mut Link, paths: &HashMap<String, String>) {
                // References identify expressions inside one inspection document.
                // Project nodes use topology IDs and must not inherit those IDs.
                l.reference = None;
                if let Some(path) = l.path.as_mut() {
                    if let Some(p) = paths.get(path) {
                        *path = p.clone();
                    }
                }
                for p in &mut l.parts {
                    links(p, paths)
                }
            }
            for n in &mut nodes {
                n.aliases.sort();
                n.aliases.dedup();
                links(&mut n.link, &canonical);
            }
            let mut edges = Vec::new();
            for mut d in data.declarations {
                let source = mapping
                    .get(&d.domain)
                    .ok_or("missing metric domain")?
                    .clone();
                let target = mapping
                    .get(&d.result)
                    .ok_or("missing metric result")?
                    .clone();
                let identity_reference =
                    d.link.extra.remove("identityReference") == Some(json!(true));
                edges.push(Edge {
                    id: format!(
                        "declaration:{}",
                        d.link.path.as_deref().unwrap_or(&d.link.name)
                    ),
                    source,
                    target,
                    file: d
                        .link
                        .definition
                        .as_ref()
                        .map(|d| d.path.clone())
                        .unwrap_or_else(|| "Без файла".into()),
                    link: d.link,
                    identity_reference,
                    ..Edge::default()
                });
            }
            let dimensions = request["dimensions"]
                .as_array()
                .ok_or("missing dimensions")?;
            let types = dimensions
                .iter()
                .map(|node| {
                    type_ids::decode(node["type"].as_str().ok_or("missing dimension type")?)
                })
                .collect::<Result<Vec<_>, CoreError>>()?;
            let lattice = graph::lattice(&types)?;
            let mut type_edges = Vec::new();
            for (source, target) in lattice {
                let source = dimensions[source]["id"]
                    .as_str()
                    .ok_or("missing source")?
                    .to_owned();
                let target = dimensions[target]["id"]
                    .as_str()
                    .ok_or("missing target")?
                    .to_owned();
                let a = &nodes[by_id[&source]];
                let b = &nodes[by_id[&target]];
                type_edges.push(Edge {
                    id: format!("subtype:{source}:{target}"),
                    source,
                    target,
                    file: a
                        .link
                        .definition
                        .as_ref()
                        .or(b.link.definition.as_ref())
                        .map(|d| d.path.clone())
                        .unwrap_or_else(|| "Без файла".into()),
                    link: Link {
                        name: "⊆".into(),
                        description: Some("Подмножество".into()),
                        ..Link::default()
                    },
                    ..Edge::default()
                });
            }
            crate::context::with(|c| {
                let mut s = c.explorer.borrow_mut();
                s.signature = signature;
                s.version = generation()?;
                s.graph = Graph {
                    nodes,
                    edges,
                    type_edges,
                    namespaces: data.namespaces,
                    extra: std::collections::BTreeMap::from([
                        ("version".into(), json!(1)),
                        ("coverage".into(), json!("project-declarations")),
                    ]),
                    ..Graph::default()
                };
                Ok(json!({"version":s.version}))
            })
        }
        _ => unreachable!("invalid fixture setup"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    fn call(method: &str, mut data: Value) -> Value {
        data["method"] = json!(method);
        match method {
            "prepare" | "publish" | "invalidate" => register_fixture(&data).unwrap(),
            "open" => open(
                parse(&data["document"]).unwrap(),
                data.get("graphDocument").map(|value| parse(value).unwrap()),
                "",
                None,
                None,
                data.get("options").map(|value| parse(value).unwrap()),
            )
            .unwrap(),
            _ => read(serde_json::from_value(data).unwrap()).unwrap(),
        }
    }
    fn register(name: &str) -> String {
        register_with_identity(name, false)
    }
    fn register_with_identity(name: &str, identity: bool) -> String {
        use crate::semantic_plan::{
            identity::{BaseIdentity, NominalDeclKey},
            Type,
        };
        let dtype = Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "core".into(),
            name: "Model".into(),
        }));
        let dtype = type_ids::encode(&dtype).unwrap();
        let mut registration = json!({"dimensions":[{"type":dtype,"link":{"name":name,"path":"base.Model"}}],"aliases":{"dimensions.Alias":dtype},"namespaces":[{"name":"core","exports":[]}]});
        if identity {
            registration["declarations"] = json!([{"domain":dtype,"result":dtype,"link":{"name":"id","path":"base.Model.id","identityReference":true}}]);
        }
        let topology = call("prepare", json!({"registration":registration}));
        if topology["ready"] == true {
            return topology["version"].as_str().unwrap().into();
        }
        let nodes: Vec<_> = topology["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(
                |n| json!({"id":n["id"],"name":name,"path":n["path"],"reference":"document-local"}),
            )
            .collect();
        let dimensions: Vec<_> = topology["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| json!({"id":n["id"],"type":n["type"]}))
            .collect();
        call(
            "publish",
            json!({"nodes":nodes,"dimensions":dimensions,"mapping":topology["mapping"]}),
        )["version"]
            .as_str()
            .unwrap()
            .into()
    }
    #[test]
    fn views_are_complete_reconstructible_and_do_not_write_semantic_rows() {
        crate::context::enter(Rc::new(crate::context::CoreContext::default()), || {
            register_with_identity("Model", true);
            let request = json!({"document":{"version":1,"kind":"dimension","name":"Model","path":"base.Model","types":[{"name":"Model","path":"base.Model"}],"metrics":[]},"options":{"order":["core"],"direction":"out","depth":1}});
            let before = crate::context::with(|c| c.store.stats());
            let first = call("open", request.clone());
            assert_eq!(
                call("graph", json!({}))["edges"][0]["identityReference"],
                true
            );
            assert!(first.get("session").is_none());
            assert!(first["view"].get("dictionary").is_none());
            assert!(first["view"]["scope"].is_object());
            assert_eq!(first, call("open", request.clone()));
            let after = crate::context::with(|c| c.store.stats());
            assert_eq!(before["object_writes"], after["object_writes"]);
            call("invalidate", json!({}));
            register_with_identity("Model", true);
            let rebuilt = call("open", request);
            assert_eq!(first["view"]["nodes"], rebuilt["view"]["nodes"]);
            assert_eq!(first["view"]["edges"], rebuilt["view"]["edges"]);
        });
    }
    #[test]
    fn selected_document_is_graph_root_instead_of_its_parent_context() {
        crate::context::enter(Rc::new(crate::context::CoreContext::default()), || {
            register("Model");
            let selected = json!({"version":1,"kind":"dimension","name":"Selected","types":[{"name":"Selected","reference":"result-local"}],"metrics":[]});
            let parent = json!({"version":1,"kind":"dimension","name":"Model","path":"base.Model","types":[{"name":"Model","path":"base.Model"}],"metrics":[]});
            let expected = call("merge", json!({"document":selected}))["root"].clone();
            let opened = call("open", json!({"document":selected,"graphDocument":parent}));
            assert_eq!(opened["root"], expected);
            assert_ne!(opened["root"], "base.Model");
        })
    }
}
