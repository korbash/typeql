use super::{
    graph::{self, Adjacency, Counts, EdgeGroup},
    model::*,
    visibility::{self, Visibility},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub focus: Option<String>,
    pub context: Option<String>,
    pub focus_link: Option<Link>,
    pub context_link: Option<Link>,
    #[serde(default = "one")]
    pub depth: usize,
    #[serde(default = "out")]
    pub direction: String,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub technical: bool,
    pub order: Option<Vec<String>>,
    #[serde(default)]
    pub disabled: Vec<String>,
}
fn one() -> usize {
    1
}
fn out() -> String {
    "out".into()
}
impl Options {
    pub fn validate(&self) -> Result<(), crate::CoreError> {
        if self.depth > 5
            || !["in", "out", "both"].contains(&self.direction.as_str())
            || self.query.len() > 1000
            || self.order.as_ref().is_some_and(|s| s.len() > 256)
            || self.disabled.len() > 4096
        {
            return Err("invalid Explorer view options".into());
        }
        Ok(())
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Drawing {
    pub nodes: Vec<Node>,
    pub groups: Vec<EdgeGroup>,
    pub edges: Vec<Edge>,
    pub max_nodes: usize,
    pub omitted: usize,
}
// Same deterministic hop semantics and budgets for drawing and import previews.
pub fn drawing(
    data: &Graph,
    adjacency: &Adjacency,
    focus: &str,
    depth: usize,
    direction: &str,
) -> Drawing {
    drawing_parts(&data.nodes, &data.edges, adjacency, focus, depth, direction)
}
fn drawing_parts(
    nodes: &[Node],
    edges: &[Edge],
    adjacency: &Adjacency,
    focus: &str,
    depth: usize,
    direction: &str,
) -> Drawing {
    let (nodes, edges, _) = adjacency.walk_parts(nodes, edges, focus, depth, direction);
    let grouped = graph::groups(&edges);
    let neighbors: HashSet<_> = grouped
        .iter()
        .filter_map(|e| {
            if e.source == focus {
                Some(e.target.clone())
            } else if e.target == focus {
                Some(e.source.clone())
            } else {
                None
            }
        })
        .collect();
    let max_nodes = (18 * depth)
        .max((40 * depth + 1).min(neighbors.len() + 1))
        .clamp(1, 200);
    let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in &grouped {
        if direction != "in" {
            adjacency.entry(&e.source).or_default().push(&e.target)
        }
        if direction != "out" {
            adjacency.entry(&e.target).or_default().push(&e.source)
        }
    }
    for ns in adjacency.values_mut() {
        ns.sort();
        ns.dedup();
    }
    let mut queue = vec![(focus, 0)];
    let mut seen = HashSet::from([focus]);
    let mut i = 0;
    while i < queue.len() {
        let (id, d) = queue[i];
        if d < depth {
            for next in adjacency.get(id).into_iter().flatten() {
                if seen.insert(*next) {
                    queue.push((next, d + 1));
                }
            }
        }
        i += 1;
    }
    let ids: HashSet<_> = queue.iter().take(max_nodes).map(|(id, _)| *id).collect();
    let mut groups: Vec<_> = grouped
        .iter()
        .filter(|&e| ids.contains(e.source.as_str()) && ids.contains(e.target.as_str()))
        .cloned()
        .collect();
    groups.sort_by(|a, b| {
        (!(a.source == focus || a.target == focus))
            .cmp(&(!(b.source == focus || b.target == focus)))
            .then(a.id.cmp(&b.id))
    });
    let omitted = queue.len().saturating_sub(ids.len()) + groups.len().saturating_sub(40 * depth);
    groups.truncate(40 * depth);
    let edges = groups.iter().flat_map(|g| g.metrics.clone()).collect();
    let mut nodes: Vec<_> = nodes
        .into_iter()
        .filter(|n| ids.contains(n.id.as_str()))
        .collect();
    nodes.sort_by(|a, b| a.id.cmp(&b.id));
    Drawing {
        nodes,
        groups,
        edges,
        max_nodes,
        omitted,
    }
}
pub fn namespace_edges(edges: &[Edge], order: &[String]) -> Vec<Edge> {
    let mut items = Vec::new();
    for (i, e) in edges.iter().enumerate() {
        let mut l = e.link.clone();
        l.extra.insert("__edge".into(), Value::from(i));
        items.push(l);
    }
    visibility::names(
        &items,
        order,
        |l| edges[l.extra["__edge"].as_u64().unwrap() as usize].identity(),
        |l| {
            edges[l.extra["__edge"].as_u64().unwrap() as usize]
                .source
                .clone()
        },
    )
    .into_iter()
    .map(|mut l| {
        let i = l.extra.remove("__edge").unwrap().as_u64().unwrap() as usize;
        let mut e = edges[i].clone();
        e.link = l;
        e
    })
    .collect()
}
#[derive(Clone, Deserialize, Serialize)]
pub struct NamespaceMetrics {
    pub visible: Vec<Edge>,
    pub additions: Vec<Edge>,
}
#[derive(Clone)]
pub struct Scoped {
    pub all_hierarchy: Graph,
    pub previews: HashMap<String, (Vec<Edge>, Adjacency)>,
    pub navigation: std::rc::Rc<super::navigation::Navigation>,
    pub id: String,
    pub visibility: Visibility,
    pub document: Document,
    pub graph: Graph,
    pub hierarchy: Graph,
    pub metric_adjacency: Adjacency,
    pub type_adjacency: Adjacency,
}
impl Scoped {
    pub fn new(
        id: String,
        graph: &Graph,
        doc: &Document,
        order: Option<&[String]>,
        disabled: &HashSet<String>,
    ) -> Self {
        Self::with_navigation(
            id,
            graph,
            doc,
            order,
            disabled,
            std::rc::Rc::new(super::navigation::Navigation::new(
                &graph.namespaces,
                order.unwrap_or(&[]),
            )),
        )
    }
    pub fn with_navigation(
        id: String,
        graph: &Graph,
        doc: &Document,
        order: Option<&[String]>,
        disabled: &HashSet<String>,
        navigation: std::rc::Rc<super::navigation::Navigation>,
    ) -> Self {
        let vis = Visibility::new(&graph.nodes, order, disabled);
        let document = visibility::filter(doc, &vis, order, disabled, &graph.edges);
        let nodes = graph
            .nodes
            .iter()
            .map(|n| vis.node(n, order.is_some()))
            .collect();
        let edges = order
            .map(|order| namespace_edges(&graph.edges, order))
            .unwrap_or_else(|| {
                graph
                    .edges
                    .iter()
                    .filter(|e| !disabled.contains(&source_path(&e.file)))
                    .cloned()
                    .collect()
            });
        let scoped = Graph {
            nodes,
            edges,
            root: graph.root.clone(),
            ..Graph::default()
        };
        let all_hierarchy = graph::hierarchy(graph, &graph.type_edges, doc);
        let mut hierarchy = all_hierarchy.clone();
        hierarchy.nodes = hierarchy
            .nodes
            .iter()
            .map(|n| vis.node(n, order.is_some()))
            .collect();
        hierarchy
            .edges
            .retain(|e| vis.available(&e.source) && vis.available(&e.target));
        for e in &mut hierarchy.edges {
            if order.is_some() {
                e.file = source_path(
                    vis.resolutions
                        .get(&e.source)
                        .into_iter()
                        .chain(vis.resolutions.get(&e.target))
                        .flat_map(|r| r.candidates.iter())
                        .find(|c| c.extra["typeId"] == e.source || c.extra["typeId"] == e.target)
                        .and_then(|c| c.definition.as_ref())
                        .map(|d| d.path.as_str())
                        .unwrap_or(&e.file),
                );
            }
        }
        let mut previews = HashMap::new();
        if let Some(order) = order {
            let names: Vec<String> = graph
                .namespaces
                .iter()
                .filter_map(|ns| ns["name"].as_str().map(str::to_owned))
                .collect();
            for name in &names {
                if order.contains(name) {
                    continue;
                }
                let mut expanded = order.to_vec();
                expanded.push(name.clone());
                let edges = namespace_edges(&graph.edges, &expanded);
                let adjacency = Adjacency::new(&edges);
                previews.insert(format!("namespace:{name}"), (edges, adjacency));
            }
            let mut expanded = order.to_vec();
            for name in names {
                if !expanded.contains(&name) {
                    expanded.push(name)
                }
            }
            let edges = namespace_edges(&graph.edges, &expanded);
            let adjacency = Adjacency::new(&edges);
            previews.insert("all".into(), (edges, adjacency));
        }
        Self {
            all_hierarchy,
            previews,
            navigation,
            id,
            visibility: vis,
            document,
            metric_adjacency: Adjacency::new(&scoped.edges),
            type_adjacency: Adjacency::new(&hierarchy.edges),
            graph: scoped,
            hierarchy,
        }
    }
    pub fn payload(&self) -> Value {
        serde_json::json!({"id":self.id,"document":self.document,"resolutions":self.visibility.resolutions,"declarations":self.visibility.declarations,"identities":self.visibility.identities,"navigation":self.navigation.payload()})
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    #[serde(flatten)]
    pub drawing: Drawing,
    pub root: String,
    pub focus: String,
    pub context: String,
    pub layout_ids: Vec<String>,
    pub choices: Vec<Node>,
    pub incoming: usize,
    pub outgoing: usize,
    pub connections: Vec<Edge>,
    pub counts: BTreeMap<String, Counts>,
    pub containers: Vec<Node>,
    pub files: Vec<String>,
    pub graph_files: Vec<String>,
    pub blocked_files: Vec<String>,
    pub blocked_metrics: usize,
    pub namespace_metrics: BTreeMap<String, NamespaceMetrics>,
    pub namespace_tree_counts: BTreeMap<String, usize>,
}
fn query(edge: &Edge, q: &str, types: bool, nodes: &HashMap<&str, &Node>) -> bool {
    q.is_empty()
        || format!(
            "{} {} {}",
            edge.link.label(),
            edge.link.description.as_deref().unwrap_or(""),
            if types {
                format!(
                    "{} {}",
                    nodes
                        .get(edge.source.as_str())
                        .map(|n| n.link.name.as_str())
                        .unwrap_or(""),
                    nodes
                        .get(edge.target.as_str())
                        .map(|n| n.link.name.as_str())
                        .unwrap_or("")
                )
            } else {
                String::new()
            }
        )
        .to_lowercase()
        .contains(q)
}
pub fn view(original: &Graph, scope: &Scoped, options: &Options) -> View {
    let types = options.kind == "types";
    let focus_id = options
        .focus_link
        .as_ref()
        .and_then(|l| {
            scope
                .visibility
                .id(l)
                .cloned()
                .or_else(|| graph::restore_focus(original, l))
        })
        .or_else(|| {
            options.focus.clone().filter(|id| {
                options.focus_link.is_none() && original.nodes.iter().any(|n| &n.id == id)
            })
        })
        .unwrap_or_else(|| original.root.clone());
    let context_id = options
        .context_link
        .as_ref()
        .and_then(|l| {
            scope
                .visibility
                .id(l)
                .cloned()
                .or_else(|| graph::restore_focus(original, l))
        })
        .or_else(|| {
            options.context.clone().filter(|id| {
                options.context_link.is_none() && original.nodes.iter().any(|n| &n.id == id)
            })
        })
        .unwrap_or_else(|| focus_id.clone());
    let focus = focus_id.as_str();
    let context = context_id.as_str();
    let query_text = options.query.trim().to_lowercase();
    let base = if types {
        &scope.hierarchy
    } else {
        &scope.graph
    };
    let nodes: HashMap<_, _> = base.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let technical: HashSet<_> = if types && !options.technical {
        base.nodes
            .iter()
            .filter(|n| matches!(n.link.path.as_deref(), Some("types.Empty" | "types.Any")))
            .map(|n| n.id.as_str())
            .filter(|_| {
                !base.nodes.iter().any(|n| {
                    n.id == focus
                        && matches!(n.link.path.as_deref(), Some("types.Empty" | "types.Any"))
                })
            })
            .collect()
    } else {
        HashSet::new()
    };
    let allowed_edges: Vec<_> = base
        .edges
        .iter()
        .filter(|e| {
            !technical.contains(e.source.as_str())
                && !technical.contains(e.target.as_str())
                && query(e, &query_text, types, &nodes)
        })
        .cloned()
        .collect();
    let unchanged = allowed_edges.len() == base.edges.len();
    let temporary;
    let adjacency = if unchanged {
        if types {
            &scope.type_adjacency
        } else {
            &scope.metric_adjacency
        }
    } else {
        temporary = Adjacency::new(&allowed_edges);
        &temporary
    };
    let mut drawing = drawing_parts(
        &base.nodes,
        &allowed_edges,
        adjacency,
        focus,
        options.depth,
        &options.direction,
    );
    // Include card components, without making them graph traversal vertices.
    let layout_ids = drawing.nodes.iter().map(|n| n.id.clone()).collect();
    let visible_ids: HashSet<_> = drawing.nodes.iter().map(|n| n.id.clone()).collect();
    let mut included = visible_ids.clone();
    let mut queue: VecDeque<_> = drawing
        .nodes
        .iter()
        .flat_map(|n| n.component_ids.clone())
        .collect();
    while let Some(id) = queue.pop_front() {
        if included.insert(id.clone()) {
            if let Some(n) = scope.graph.nodes.iter().find(|n| n.id == id) {
                queue.extend(n.component_ids.clone());
                drawing.nodes.push(n.clone());
            }
        }
    }
    let possible_base = if types {
        &scope.all_hierarchy
    } else {
        original
    };
    let possible_edges: Vec<_> = possible_base
        .edges
        .iter()
        .filter(|e| {
            !technical.contains(e.source.as_str())
                && !technical.contains(e.target.as_str())
                && query(e, &query_text, types, &nodes)
        })
        .cloned()
        .collect();
    let (_, potential, _) = Adjacency::new(&possible_edges).walk_parts(
        &possible_base.nodes,
        &possible_edges,
        focus,
        options.depth,
        &options.direction,
    );
    let allowed_ids: HashSet<_> = allowed_edges.iter().map(|e| e.id.as_str()).collect();
    let blocked: Vec<_> = potential
        .iter()
        .filter(|e| !allowed_ids.contains(e.id.as_str()))
        .cloned()
        .collect();
    let declaration_files = |e: &Edge| {
        [&e.source, &e.target]
            .iter()
            .flat_map(|id| {
                original
                    .nodes
                    .iter()
                    .find(|n| &n.id == *id)
                    .into_iter()
                    .flat_map(|n| {
                        n.declarations
                            .iter()
                            .filter_map(|d| d.definition.as_ref().map(|d| source_path(&d.path)))
                    })
            })
            .collect::<Vec<_>>()
    };
    let mut blocked_files: Vec<String> = blocked
        .iter()
        .flat_map(|e| {
            if types {
                declaration_files(e)
                    .into_iter()
                    .filter(|p| options.disabled.contains(p))
                    .collect()
            } else {
                vec![e.file.clone()]
            }
        })
        .collect();
    let mut blocked_metrics = blocked.len();
    let mut namespace_metrics = BTreeMap::new();
    if let Some(order) = &options.order {
        let names: Vec<_> = original
            .namespaces
            .iter()
            .filter_map(|ns| ns["name"].as_str().map(str::to_owned))
            .collect();
        if types {
            blocked_files = visibility::missing(&original.nodes, &blocked, order, &names)
        } else {
            let current: HashSet<_> = drawing.edges.iter().map(Edge::identity).collect();
            let draw = |key: &str| {
                let (edges, adjacency) = &scope.previews[key];
                let filtered: Vec<_> = edges
                    .iter()
                    .filter(|e| query(e, &query_text, false, &nodes))
                    .cloned()
                    .collect();
                if query_text.is_empty() {
                    drawing_parts(
                        &original.nodes,
                        &filtered,
                        adjacency,
                        focus,
                        options.depth,
                        &options.direction,
                    )
                } else {
                    drawing_parts(
                        &original.nodes,
                        &filtered,
                        &Adjacency::new(&filtered),
                        focus,
                        options.depth,
                        &options.direction,
                    )
                }
            };
            for name in &names {
                let additions = if order.contains(name) {
                    vec![]
                } else {
                    draw(&format!("namespace:{name}"))
                        .edges
                        .into_iter()
                        .filter(|e| !current.contains(&e.identity()))
                        .collect()
                };
                namespace_metrics.insert(
                    name.clone(),
                    NamespaceMetrics {
                        visible: drawing
                            .edges
                            .iter()
                            .filter(|e| e.link.namespace.as_ref() == Some(name))
                            .cloned()
                            .collect(),
                        additions,
                    },
                );
            }
            let additions: Vec<_> = draw("all")
                .edges
                .into_iter()
                .filter(|e| !current.contains(&e.identity()))
                .collect();
            blocked_metrics = additions.len();
            blocked_files = additions
                .iter()
                .flat_map(|e| {
                    e.link
                        .name_aliases
                        .as_ref()
                        .unwrap_or(&e.link.exports)
                        .iter()
                        .map(|a| a.namespace.clone())
                        .filter(|n| !order.contains(n))
                })
                .collect();
        }
    }
    let unique = |mut files: Vec<String>| {
        files.sort();
        files.dedup();
        files
    };
    let files = unique(
        original
            .edges
            .iter()
            .map(|e| source_path(&e.file))
            .chain(original.nodes.iter().flat_map(|n| {
                n.declarations
                    .iter()
                    .chain(std::iter::once(&n.link))
                    .filter_map(|d| d.definition.as_ref().map(|d| source_path(&d.path)))
            }))
            .collect(),
    );
    let graph_files = unique(
        potential
            .iter()
            .flat_map(|e| {
                if types {
                    declaration_files(e)
                } else {
                    vec![e.file.clone()]
                }
            })
            .collect(),
    );
    let connections: Vec<_> = allowed_edges
        .iter()
        .filter(|e| e.source == context || e.target == context)
        .cloned()
        .collect();
    let incoming = connections.iter().filter(|e| e.target == context).count();
    let outgoing = connections.iter().filter(|e| e.source == context).count();
    let mut choices: Vec<_> = base
        .nodes
        .iter()
        .map(|n| Node {
            id: n.id.clone(),
            link: Link {
                name: n.link.name.clone(),
                path: n.link.path.clone(),
                ..Link::default()
            },
            url: n.url.clone(),
            ..Node::default()
        })
        .collect();
    choices.sort_by(|a, b| a.link.name.cmp(&b.link.name).then(a.id.cmp(&b.id)));
    let namespace_tree_counts = scope
        .navigation
        .graph_counts(&namespace_metrics, options.order.as_deref().unwrap_or(&[]));
    View {
        namespace_tree_counts,
        drawing,
        layout_ids,
        root: original.root.clone(),
        focus: focus.into(),
        context: context.into(),
        choices,
        incoming,
        outgoing,
        connections,
        counts: graph::counts(if types { &scope.hierarchy } else { original }, context),
        containers: scope
            .graph
            .nodes
            .iter()
            .filter(|n| n.component_ids.iter().any(|id| id == focus))
            .cloned()
            .collect(),
        files,
        graph_files,
        blocked_files: unique(blocked_files),
        blocked_metrics,
        namespace_metrics,
    }
}
