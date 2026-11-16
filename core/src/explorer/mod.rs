//! One Explorer model per CoreContext. Scope and view caches are tied to its
//! generation; local expressions belong to a bounded session in that generation.
mod budget;
mod graph;
pub(crate) mod model;
mod navigation;
mod views;
mod visibility;
use model::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
#[derive(Clone, Deserialize, Serialize)]
struct Dimension {
    #[serde(rename = "type")]
    dtype: String,
    link: Link,
    #[serde(default)]
    rank: usize,
}
#[derive(Clone, Deserialize, Serialize)]
struct Declaration {
    domain: String,
    result: String,
    link: Link,
}
#[derive(Clone, Default, Deserialize, Serialize)]
struct Registration {
    #[serde(default)]
    dimensions: Vec<Dimension>,
    #[serde(default)]
    declarations: Vec<Declaration>,
    #[serde(default)]
    aliases: HashMap<String, String>,
    #[serde(default)]
    namespaces: Vec<Value>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Store {
    signature: String,
    version: String,
    pending: Option<(String, Registration)>,
    graph: Graph,
}
/// Publication retains an immutable graph in O(1). A writer forks it only
/// when it actually changes the graph, independently of database readers.
#[derive(Clone, Default)]
pub(crate) struct State(std::sync::Arc<Store>);
impl State {
    /// Request-local logical inspection uses the pinned saved revision.
    pub(crate) fn for_revision(version: String) -> Self {
        Self(std::sync::Arc::new(Store { version, ..Store::default() }))
    }
    pub(crate) fn snapshot(&self) -> Option<std::sync::Arc<Store>> {
        (!self.0.version.is_empty()).then(|| self.0.clone())
    }
    pub(crate) fn from_snapshot(snapshot: std::sync::Arc<Store>) -> Self {
        Self(snapshot)
    }
}
impl std::ops::Deref for State {
    type Target = Store;
    fn deref(&self) -> &Store {
        &self.0
    }
}
impl std::ops::DerefMut for State {
    fn deref_mut(&mut self) -> &mut Store {
        std::sync::Arc::make_mut(&mut self.0)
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
fn parse<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, crate::CoreError> {
    serde_json::from_value(v.clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid Explorer data: {e}")))
}
fn key(v: &Value) -> String {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    v.to_string().hash(&mut hash);
    format!("{:016x}", hash.finish())
}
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
pub(crate) fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    if let Some(nodes) = request["nodes"]
        .as_array()
        .filter(|_| matches!(request["method"].as_str(), Some("prepare" | "provenance")))
    {
        crate::context::with_sets(|e| {
            for n in nodes {
                let n = parse::<crate::sets::Node>(n)?;
                e.insert(n)?;
            }
            Ok(())
        })?;
    }
    match request["method"].as_str().unwrap_or("") {
        "formula" | "provenance" => crate::presentation::evaluate(request),
        "namespace_visibility" | "namespace_tree" => navigation::evaluate(request),
        "navigation" => crate::context::with(|c| {
            let s = c.explorer.borrow();
            let order: Vec<String> = parse(&request["order"])?;
            let (id, navigation) = s.navigation(&order);
            let mut result = navigation.payload();
            result["id"] = json!(id);
            result["version"] = json!(s.version);
            Ok(result)
        }),
        "invalidate" => crate::context::with(|c| {
            *c.explorer.borrow_mut() = State::default();
            Ok(json!(true))
        }),
        "prepare" => {
            let mut data: Registration = parse(&request["registration"])?;
            crate::context::with_sets(|engine| {
                for d in &mut data.declarations {
                    if let Some(mut inputs) = d.link.extra.remove("identityRequest") {
                        inputs["method"] = json!("identity_reference");
                        inputs["null"] = request["null"].clone();
                        let value = crate::semantics::evaluate(engine, &inputs)?;
                        if value == true {
                            d.link.extra.insert("identityReference".into(), value);
                        }
                    }
                }
                Ok(())
            })?;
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
                let mut roots = Vec::new();
                let mut paths = serde_json::Map::new();
                for d in &data.dimensions {
                    roots.push(json!(d.dtype));
                    if let Some(path) = &d.link.path {
                        paths.entry(d.dtype.clone()).or_insert_with(|| json!(path));
                    }
                }
                for d in &data.declarations {
                    roots.extend([json!(d.domain), json!(d.result)]);
                }
                let topology = crate::context::with_sets(|engine| {
                    engine.with_scratch(|engine| {
                        crate::inspection::evaluate(
                            engine,
                            &json!({"method":"graph_nodes","roots":roots,"paths":paths}),
                        )
                    })
                })?;
                crate::context::with(|c| {
                    let mut s = c.explorer.borrow_mut();
                    s.pending = Some((signature, data));
                    Ok::<_, crate::CoreError>(())
                })?;
                Ok(topology)
            })
        }
        "publish" => {
            let mut nodes: Vec<Node> = parse(&request["nodes"])?;
            let mapping: HashMap<String, String> = parse(&request["mapping"])?;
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
            let dimensions = request["dimensions"].clone();
            let lattice = crate::context::with_sets(|e| {
                crate::inspection::evaluate(e, &json!({"method":"lattice","dimensions":dimensions}))
            })?;
            let mut type_edges = Vec::new();
            for edge in lattice.as_array().ok_or("invalid type lattice")? {
                let source = edge["source"].as_str().ok_or("missing source")?.to_owned();
                let target = edge["target"].as_str().ok_or("missing target")?.to_owned();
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
        "resource" => crate::context::with(|c| {
            let s = c.explorer.borrow();
            let order: Vec<String> = if request["order"].is_null() {
                s.graph
                    .namespaces
                    .iter()
                    .filter_map(|ns| ns["name"].as_str().map(str::to_owned))
                    .collect()
            } else {
                parse(&request["order"])?
            };
            let (id, navigation) = s.navigation(&order);
            let mut result = json!({"version":s.version,"navigationId":id});
            if request["knownVersion"] != s.version {
                result["namespaces"] = json!(s.graph.namespaces);
            }
            if request["knownNavigation"] != id {
                result["navigation"] = navigation.payload();
            }
            Ok(result)
        }),
        "graph" => crate::context::with(|c| Ok(json!(c.explorer.borrow().graph))),
        "ready" => crate::context::with(|c| {
            let state = c.explorer.borrow();
            Ok(json!({"ready":!state.version.is_empty(),"version":state.version}))
        }),
        "open" => {
            let mut doc: Document = parse(&request["document"])?;
            doc.strip_catalog();
            let graph_doc = request
                .get("graphDocument")
                .map(parse)
                .transpose()?
                .unwrap_or_else(|| doc.clone());
            let doc = graph::enrich(&doc, &graph_doc);
            let snapshot = request["objectUrl"].as_str().unwrap_or("");
            let reference = request["reference"].as_str();
            let url = request["documentUrl"].as_str().map(str::to_owned);
            crate::context::with(|c| {
                let state = c.explorer.borrow();
                let graph = if request.get("graphDocument").is_some() {
                    graph::merge_current(&doc, snapshot, &state.graph, reference, url)
                } else {
                    graph::merge(&doc, snapshot, &state.graph, reference, url)
                };
                let mut opened = json!({"version":state.version,"root":graph.root,"document":doc,
                    "resource":{"version":state.version,"namespaces":state.graph.namespaces}});
                if let Some(value) = request.get("options") {
                    let mut options: views::Options = parse(value)?;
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
        "select" => {
            let mut doc: Document = parse(&request["document"])?;
            if let Some(current) = request.get("current") {
                doc = graph::enrich(&doc, &parse(current)?);
            }
            doc.strip_catalog();
            Ok(json!(graph::select(
                &doc,
                request["reference"].as_str(),
                request["member"].as_str(),
                request["dimension"].as_str(),
                request["component"].as_str()
            )?))
        }
        // Fixture operations exercise exactly the production algorithms through
        // the native boundary, without shipping a JS semantic implementation.
        "fixture_view" => {
            let doc: Document = parse(&request["document"])?;
            let original: Graph = parse(&request["graph"])?;
            let graph = graph::merge(
                &doc,
                request["objectUrl"].as_str().unwrap_or(""),
                &original,
                request["reference"].as_str(),
                request["documentUrl"].as_str().map(str::to_owned),
            );
            let options: views::Options = parse(&request["options"])?;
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
            if request["knownScope"] != scope_key {
                view["scope"] = scope.payload();
            }
            Ok(view)
        }
        "merge" => Ok(json!(graph::merge(
            &parse(&request["document"])?,
            request["objectUrl"].as_str().unwrap_or(""),
            &parse(&request.get("graph").cloned().unwrap_or(json!({})))?,
            request["reference"].as_str(),
            request["documentUrl"].as_str().map(str::to_owned)
        ))),
        "hierarchy" => Ok(json!(graph::hierarchy(
            &parse(&request["graph"])?,
            &parse::<Vec<Edge>>(&request["edges"])?,
            &parse(&request["document"])?
        ))),
        "groups" => Ok(json!(graph::groups(&parse::<Vec<Edge>>(
            &request["edges"]
        )?))),
        "counts" => Ok(json!(graph::counts(
            &parse(&request["graph"])?,
            request["focus"].as_str().unwrap_or("")
        ))),
        "neighborhood" => {
            let g: Graph = parse(&request["graph"])?;
            let (nodes, edges, distance) = graph::Adjacency::new(&g.edges).walk(
                &g,
                request["focus"].as_str().unwrap_or(""),
                request["depth"].as_u64().unwrap_or(1) as usize,
                request["direction"].as_str().unwrap_or("out"),
            );
            Ok(json!({"nodes":nodes,"edges":edges,"distance":distance}))
        }
        "resolve" => {
            let nodes = parse::<Vec<Node>>(&request["nodes"])?;
            let order = request.get("order").map(parse::<Vec<String>>).transpose()?;
            let disabled =
                parse::<HashSet<String>>(&request.get("disabled").cloned().unwrap_or(json!([])))?;
            let v = visibility::Visibility::new(&nodes, order.as_deref(), &disabled);
            let l = parse(&request["link"])?;
            let mut r = v.resolve(&l);
            if request["allDeclarations"] == true {
                r.candidates = v
                    .id(&l)
                    .and_then(|id| v.declarations.get(id))
                    .cloned()
                    .unwrap_or_default();
            }
            Ok(json!(r))
        }
        "missing" => Ok(json!(visibility::missing(
            &parse::<Vec<Node>>(&request["nodes"])?,
            &parse::<Vec<Edge>>(&request["edges"])?,
            &parse::<Vec<String>>(&request["enabled"])?,
            &parse::<Vec<String>>(&request["available"])?
        ))),
        "names" => {
            let items = parse::<Vec<Link>>(&request["items"])?;
            let order = parse::<Vec<String>>(&request["order"])?;
            Ok(json!(visibility::names(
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
            )))
        }
        "namespace_edges" => Ok(json!(views::namespace_edges(
            &parse::<Vec<Edge>>(&request["edges"])?,
            &parse::<Vec<String>>(&request["order"])?
        ))),
        "drawing" => {
            let mut graph: Graph = parse(&request["graph"])?;
            if let Some(order) = request.get("order") {
                graph.edges = views::namespace_edges(&graph.edges, &parse::<Vec<String>>(order)?)
            }
            let options: views::Options = parse(&request["options"])?;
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
        "namespace_metrics" => {
            let mut graph: Graph = parse(&request["graph"])?;
            let options: views::Options = parse(&request["options"])?;
            graph.namespaces = parse::<Vec<String>>(&request["names"])?
                .into_iter()
                .map(|name| json!({"name":name}))
                .collect();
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
        method => Err(format!("unknown Explorer operation {method}").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    fn call(method: &str, mut data: Value) -> Value {
        data["operation"] = json!("explorer");
        data["method"] = json!(method);
        crate::dispatch(data).unwrap()
    }
    fn register(name: &str) -> String {
        register_with_identity(name, false)
    }
    fn register_with_identity(name: &str, identity: bool) -> String {
        let mut registration = json!({"dimensions":[{"type":"explorer-atom","link":{"name":name,"path":"base.Model"}}],"aliases":{"dimensions.Alias":"explorer-atom"},"namespaces":[{"name":"core","exports":[]}]});
        if identity {
            registration["declarations"] = json!([{"domain":"explorer-atom","result":"explorer-atom","link":{"name":"id","path":"base.Model.id","identityReference":true}}]);
        }
        let topology = call(
            "prepare",
            json!({"registration":registration,"nodes":[{"key":"explorer-atom","tag":"atom","name":"Model"}]}),
        );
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
    #[test]
    fn provenance_reads_typed_arena_and_bounds_cycles() {
        crate::context::enter(Rc::new(crate::context::CoreContext::default()), || {
            let left = crate::arena::put(json!({"tag":"literal","value":2})).unwrap();
            let right = crate::arena::put(json!({"tag":"literal","value":3})).unwrap();
            let id = crate::arena::put(
                json!({"tag":"compare","operator":"=","left":left,"right":right}),
            )
            .unwrap();
            assert_eq!(
                call("formula", json!({"expression":id}))["code"],
                "(2 == 3)"
            );
            crate::catalog::register_plans(
                serde_json::from_value(json!([
                    {"id":900,"tag":"filter","name":"Local","input":900,"conditions":[id]}
                ]))
                .unwrap(),
            )
            .unwrap();
            let result = call(
                "provenance",
                json!({"type":"explorer-atom","nodes":[{"key":"explorer-atom","tag":"atom","name":"Model"}],"plan":900,"labels":{"plans":{"900":"local.Model"}}}),
            );
            assert_eq!(result["construction"]["expression"], "(2 == 3)");
            assert_eq!(result["construction"]["children"][0]["truncated"], true);
            assert_eq!(result["structure"]["operation"], "atom");
        })
    }
}
