//! Reconciliation uses declared addresses, carrier/literal identity and explicit
//! snapshot references. Names alone never identify a local expression.
use super::model::*;
use crate::sets::TypeWire;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
fn literal_key(l: &Link, paths: &HashMap<String, String>) -> Option<String> {
    if l.kind.as_deref() != Some("literal") {
        return None;
    }
    let base = l
        .literal_base
        .as_ref()
        .map(|p| paths.get(p).unwrap_or(p).as_str())
        .unwrap_or("");
    let value = l.literal.clone().unwrap_or_else(|| json!(l.name));
    Some(format!("literal:{base}:{}", value))
}
fn identity(
    l: &Link,
    paths: &HashMap<String, String>,
    literals: &HashMap<String, String>,
    structure: bool,
) -> String {
    if !structure {
        if let Some(p) = &l.path {
            return paths.get(p).unwrap_or(p).clone();
        }
        if let Some(r) = &l.reference {
            return format!("ref:{r}");
        }
    }
    if let Some(key) = literal_key(l, paths) {
        return if structure {
            key
        } else {
            literals.get(&key).cloned().unwrap_or(key)
        };
    }
    if l.parts.is_empty() {
        return l
            .path
            .as_ref()
            .map(|p| paths.get(p).unwrap_or(p).clone())
            .unwrap_or_else(|| json!([l.name, l.kind, l.definition]).to_string());
    }
    let mut parts: Vec<_> = l
        .parts
        .iter()
        .map(|p| identity(p, paths, literals, structure))
        .collect();
    if matches!(l.operator.as_deref(), Some("union" | "intersection")) {
        parts.sort();
    }
    format!(
        "{}:{}({})",
        l.operator.as_deref().unwrap_or("parts"),
        json!(l.field_names),
        parts.join(",")
    )
}
// Generation-local IDs are never used to reconcile a focus after reset.
// Reuse the same address/reference/literal/composite identity as snapshot merge.
pub fn restore_focus(data: &Graph, link: &Link) -> Option<String> {
    let mut paths = HashMap::new();
    for node in &data.nodes {
        for path in node
            .link
            .path
            .iter()
            .chain(node.aliases.iter())
            .chain(node.declarations.iter().filter_map(|d| d.path.as_ref()))
            .chain(node.link.exports.iter().filter_map(|e| e.path.as_ref()))
        {
            paths.entry(path.clone()).or_insert_with(|| node.id.clone());
        }
    }
    if let Some(path) = &link.path {
        return paths.get(path).cloned();
    }
    if let Some(reference) = &link.reference {
        return data
            .nodes
            .iter()
            .find(|n| n.link.reference.as_ref() == Some(reference))
            .map(|n| n.id.clone());
    }
    if link.parts.is_empty() && link.kind.as_deref() != Some("literal") {
        return None;
    }
    let literals = HashMap::new();
    let expected = identity(link, &paths, &literals, true);
    let mut matches = data
        .nodes
        .iter()
        .filter(|n| identity(&n.link, &paths, &literals, true) == expected);
    let found = matches.next()?;
    matches.next().is_none().then(|| found.id.clone())
}
struct Merge<'a> {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    project_ids: HashSet<String>,
    paths: HashMap<String, String>,
    literals: HashMap<String, String>,
    snapshot: &'a str,
    canonical_document: bool,
}
impl<'a> Merge<'a> {
    fn saved(&self, reference: Option<&str>, metric: Option<&str>) -> Option<String> {
        if self.snapshot.is_empty() {
            return None;
        }
        let key = if let Some(r) = reference {
            format!("&ref={}", encode(r))
        } else if let Some(m) = metric {
            format!("&metric={}", encode(m))
        } else {
            String::new()
        };
        Some(format!(
            "{}{}inspect=1{key}",
            self.snapshot,
            if self.snapshot.contains('?') {
                '&'
            } else {
                '?'
            }
        ))
    }
    fn node(&mut self, l: &Link, fallback: &str, url: Option<String>) -> String {
        let key = identity(l, &self.paths, &self.literals, false);
        let matched = self
            .nodes
            .iter()
            .position(|n| identity(&n.link, &self.paths, &self.literals, false) == key);
        let matched = matched.or_else(|| {
            if l.path.is_none() && l.reference.is_none() && !l.parts.is_empty() {
                let shape = identity(l, &self.paths, &self.literals, true);
                let matches: Vec<_> = self
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| {
                        n.link.path.is_some()
                            && n.link.name == l.name
                            && identity(&n.link, &self.paths, &self.literals, true) == shape
                    })
                    .map(|(i, _)| i)
                    .collect();
                (matches.len() == 1).then(|| matches[0])
            } else {
                None
            }
        });
        if let Some(i) = matched {
            if self.nodes[i].link.path.is_some()
                && self.nodes[i].link.kind.as_deref() == Some("literal")
                && l.path.is_none()
            {
                return self.nodes[i].id.clone();
            }
            if !self.snapshot.is_empty() && self.project_ids.contains(&self.nodes[i].id) {
                return self.nodes[i].id.clone();
            }
        }
        let id = matched
            .map(|i| self.nodes[i].id.clone())
            .unwrap_or_else(|| {
                format!(
                    "{}{}",
                    if self.snapshot.is_empty() {
                        ""
                    } else {
                        "snapshot:"
                    },
                    if let Some(r) = &l.reference {
                        format!("ref:{r}")
                    } else {
                        l.path.clone().unwrap_or_else(|| {
                            if fallback.is_empty() {
                                format!("type:{key}")
                            } else {
                                fallback.into()
                            }
                        })
                    }
                )
            });
        let mut out = matched
            .map(|i| self.nodes[i].clone())
            .unwrap_or_else(|| Node {
                id: id.clone(),
                ..Node::default()
            });
        // Preserve omitted properties while allowing fresh declaration metadata.
        let mut link = l.clone();
        if self.project_ids.contains(&id) && out.link.path.is_some() {
            link.name = out.link.name.clone();
            link.path = out.link.path.clone();
        }
        link.path = link.path.or(out.link.path);
        link.reference = link.reference.or(out.link.reference);
        link.description = link.description.or(out.link.description);
        link.definition = link.definition.or(out.link.definition);
        if link.parts.is_empty() {
            link.parts = out.link.parts
        }
        if link.field_names.is_empty() {
            link.field_names = out.link.field_names
        }
        if link.exports.is_empty() {
            link.exports = out.link.exports
        }
        out.link = link;
        out.url = url
            .or(out.url)
            .or_else(|| {
                l.reference
                    .as_deref()
                    .and_then(|r| self.saved(Some(r), None))
            })
            .or_else(|| l.path.as_ref().map(|p| model_url(p)));
        if let Some(i) = matched {
            self.nodes[i] = out
        } else {
            self.nodes.push(out)
        }
        id
    }
    fn metric(&mut self, source: &str, m: &Document, doc: &Document) {
        if m.link.extra.contains_key("error")
            || m.link.extra.get("identityReference") == Some(&json!(true))
            || m.types.is_empty()
        {
            return;
        }
        let named = self
            .nodes
            .iter()
            .any(|n| n.id == source && self.project_ids.contains(source) && n.link.path.is_some());
        if !self.snapshot.is_empty()
            && (named && !self.canonical_document
                || self
                    .edges
                    .iter()
                    .any(|e| e.source == source && e.link.name == m.link.name))
        {
            return;
        }
        // A declaration and its applied inspection may serialize equivalent
        // result sets differently (for example Number vs 0 | Number). The
        // semantic metric identity includes the result type; use its canonical
        // project target before creating another presentation node.
        let target = self
            .edges
            .iter()
            .find(|edge| {
                edge.source == source
                    && edge.link.name == m.link.name
                    && m.link.semantic_id.is_some()
                    && edge.link.semantic_id == m.link.semantic_id
            })
            .map(|edge| edge.target.clone())
            .unwrap_or_else(|| self.node(&m.result(), "", None));
        let matching = self.edges.iter().position(|e| {
            e.source == source
                && e.target == target
                && e.link.name == m.link.name
                && if e.link.semantic_id.is_some() && m.link.semantic_id.is_some() {
                    e.link.semantic_id == m.link.semantic_id
                } else {
                    match (&e.link.definition, &m.link.definition) {
                        (Some(a), Some(b)) => a.path == b.path && a.line == b.line,
                        (None, None) => true,
                        _ => false,
                    }
                }
        });
        let member = m
            .link
            .extra
            .get("member")
            .and_then(Value::as_str)
            .unwrap_or(&m.link.name);
        let id = matching
            .map(|i| self.edges[i].id.clone())
            .unwrap_or_else(|| format!("application:{source}:{member}"));
        let existing = matching.map(|i| self.edges[i].clone());
        let mut link = m.link.clone();
        if let Some(e) = &existing {
            let mut seen = HashSet::new();
            link.exports = e
                .link
                .exports
                .iter()
                .chain(link.exports.iter())
                .filter(|e| seen.insert(e.identity()))
                .cloned()
                .collect();
            link.path = link.path.or(e.link.path.clone());
            link.semantic_id = link.semantic_id.or(e.link.semantic_id.clone());
        }
        link.extra.insert("status".into(), json!("selected"));
        let url = existing
            .as_ref()
            .and_then(|e| e.url.clone())
            .or_else(|| {
                (self.canonical_document && named)
                    .then(|| link.path.as_ref().map(|p| model_url(p)))
                    .flatten()
            })
            .or_else(|| self.saved(doc.link.reference.as_deref(), (!doc.link.extra.contains_key("saved")).then_some(member)))
            .or_else(|| link.path.as_ref().map(|p| model_url(p)));
        let edge = Edge {
            id,
            source: source.into(),
            target,
            file: m
                .link
                .definition
                .as_ref()
                .or(doc.link.definition.as_ref())
                .map(|d| d.path.clone())
                .unwrap_or_else(|| "Без файла".into()),
            link,
            url,
            ..Edge::default()
        };
        if let Some(i) = matching {
            self.edges[i] = edge
        } else {
            self.edges.push(edge)
        }
    }
    fn document(&mut self, doc: &Document, reference: Option<&str>, url: Option<String>) -> String {
        let source = if doc.metric() {
            doc.source.clone().unwrap_or_else(|| Link {
                name: "Unit".into(),
                ..Link::default()
            })
        } else {
            let mut l = doc.result();
            l.name = doc.link.name.clone();
            l.path = doc.link.path.clone().or(l.path);
            l.reference = reference
                .map(str::to_owned)
                .or(doc.link.reference.clone())
                .or(l.reference);
            l.description = doc.link.description.clone().or(l.description);
            l.definition = doc.link.definition.clone().or(l.definition);
            l
        };
        let fallback = if doc.metric() {
            format!(
                "source:{}",
                doc.link.path.as_deref().unwrap_or(&doc.link.name)
            )
        } else if doc.types.is_empty() {
            format!("root:{}", doc.link.name)
        } else {
            String::new()
        };
        let id = self.node(&source, &fallback, url);
        if doc.metric() {
            self.metric(&id, doc, doc)
        }
        for metric in &doc.metrics {
            self.metric(&id, metric, doc)
        }
        id
    }
    fn expand(&mut self, id: &str, seen: &mut HashSet<String>) {
        if !seen.insert(id.into()) {
            return;
        }
        let Some(node) = self.nodes.iter().find(|n| n.id == id).cloned() else {
            return;
        };
        if node.link.parts.is_empty() || node.link.kind.as_deref() == Some("literal") {
            return;
        }
        let mut ids = Vec::new();
        for (i, part) in node.link.parts.iter().enumerate() {
            let key = identity(part, &self.paths, &self.literals, false);
            let existing = self
                .nodes
                .iter()
                .find(|n| {
                    part.reference.is_some() && n.link.reference == part.reference
                        || identity(&n.link, &self.paths, &self.literals, false) == key
                })
                .map(|n| n.id.clone());
            let child = existing.unwrap_or_else(|| self.node(part, "", None));
            let index = self.nodes.iter().position(|n| n.id == child).unwrap();
            if !self.snapshot.is_empty()
                && part.reference.is_none()
                && !self.project_ids.contains(&child)
            {
                self.nodes[index].url = None
            }
            if let Some(url) = &node.url {
                if self.nodes[index].url.is_none() {
                    self.nodes[index].url = Some(component_url(url, i + 1));
                }
            }
            ids.push(child.clone());
            self.expand(&child, seen)
        }
        self.nodes
            .iter_mut()
            .find(|n| n.id == id)
            .unwrap()
            .component_ids = ids;
    }
}
pub fn component_url(url: &str, index: usize) -> String {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let mut params: Vec<_> = query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if let Some(i) = params.iter().position(|p| p.starts_with("component=")) {
        params[i] = format!("{}.{index}", params[i]);
    } else {
        params.push(format!("component={index}"))
    }
    format!("{path}?{}", params.join("&"))
}
/// Only explicitly addressed declarations may gain missing current relations.
/// Local references and frozen source/formula metadata retain their own context.
pub fn enrich(frozen: &Document, current: &Document) -> Document {
    let mut out = frozen.clone();
    if frozen.link.path.is_none() || frozen.link.path != current.link.path {
        return out;
    }
    if out.related.is_none() {
        out.related = current.related.clone();
    }
    for child in &mut out.metrics {
        if let Some(path) = child.link.path.as_ref() {
            if let Some(live) = current
                .metrics
                .iter()
                .find(|m| m.link.path.as_ref() == Some(path))
            {
                *child = enrich(child, live);
            }
        }
    }
    out
}
pub fn merge(
    doc: &Document,
    snapshot: &str,
    project: &Graph,
    reference: Option<&str>,
    url: Option<String>,
) -> Graph {
    merge_document(doc, snapshot, project, reference, url, false)
}
// Only a fresh inspection from this generation may add applications to a named
// snapshot entry. Frozen declarations still cannot replace current project data.
pub fn merge_current(
    doc: &Document,
    snapshot: &str,
    project: &Graph,
    reference: Option<&str>,
    url: Option<String>,
) -> Graph {
    merge_document(doc, snapshot, project, reference, url, true)
}
fn merge_document(
    doc: &Document,
    snapshot: &str,
    project: &Graph,
    reference: Option<&str>,
    url: Option<String>,
    canonical_document: bool,
) -> Graph {
    let mut m = Merge {
        nodes: project.nodes.clone(),
        edges: project
            .edges
            .iter()
            .filter(|e| !e.identity_reference)
            .cloned()
            .collect(),
        project_ids: project.nodes.iter().map(|n| n.id.clone()).collect(),
        paths: HashMap::new(),
        literals: HashMap::new(),
        snapshot,
        canonical_document,
    };
    for n in &mut m.nodes {
        n.url = n.link.path.as_ref().map(|p| model_url(p));
        let path = n.link.path.as_ref().unwrap_or(&n.id);
        m.paths.insert(path.clone(), path.clone());
        for a in &n.aliases {
            m.paths.insert(a.clone(), path.clone());
        }
    }
    for e in &mut m.edges {
        e.url = e.link.path.as_ref().map(|p| model_url(p));
    }
    for n in &m.nodes {
        if let Some(key) = literal_key(&n.link, &m.paths) {
            m.literals
                .insert(key, n.link.path.clone().unwrap_or_else(|| n.id.clone()));
        }
        for p in &n.link.parts {
            if let Some(key) = literal_key(p, &m.paths) {
                if m.nodes.iter().any(|other| {
                    other.link.path == n.link.path && n.link.kind.as_deref() == Some("literal")
                }) {
                    m.literals
                        .insert(key, n.link.path.clone().unwrap_or_else(|| n.id.clone()));
                }
            }
        }
    }
    let root = m.document(doc, reference, url.or_else(|| m.saved(reference, None)));
    for (r, other) in &doc.references {
        let u = m.saved(Some(r), None);
        m.document(other, Some(r), u);
    }
    let mut edges = m.edges.clone();
    edges.sort_by(|a, b| {
        (a.source != root)
            .cmp(&(b.source != root))
            .then(a.id.cmp(&b.id))
    });
    for e in edges {
        if let Some(url) = e.url {
            for (id, part) in [(e.target, "result"), (e.source, "domain")] {
                if let Some(n) = m
                    .nodes
                    .iter_mut()
                    .find(|n| n.id == id && n.link.path.is_none() && n.url.is_none())
                {
                    n.url = Some(format!("{url}&dimension={part}"));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    let mut i = 0;
    while i < m.nodes.len() {
        let id = m.nodes[i].id.clone();
        m.expand(&id, &mut seen);
        i += 1;
    }
    for e in &mut m.edges {
        e.file = source_path(&e.file)
    }
    Graph {
        root,
        nodes: m.nodes,
        edges: m.edges,
        type_edges: project.type_edges.clone(),
        namespaces: project.namespaces.clone(),
        ..Graph::default()
    }
}
#[derive(Clone, Deserialize, Serialize)]
pub struct EdgeGroup {
    pub id: String,
    pub source: String,
    pub target: String,
    pub metrics: Vec<Edge>,
}
pub fn groups(edges: &[Edge]) -> Vec<EdgeGroup> {
    let mut ids = HashMap::new();
    let mut result: Vec<EdgeGroup> = Vec::new();
    for edge in edges {
        let id = format!("connection:{}", json!([edge.source, edge.target]));
        let i = *ids.entry(id.clone()).or_insert_with(|| {
            let i = result.len();
            result.push(EdgeGroup {
                id,
                source: edge.source.clone(),
                target: edge.target.clone(),
                metrics: vec![],
            });
            i
        });
        result[i].metrics.push(edge.clone());
    }
    for group in &mut result {
        group
            .metrics
            .sort_by(|a, b| a.link.name.cmp(&b.link.name).then(a.id.cmp(&b.id)))
    }
    result
}
#[derive(Clone, Default)]
pub struct Adjacency {
    pub incoming: HashMap<String, Vec<usize>>,
    pub outgoing: HashMap<String, Vec<usize>>,
}
impl Adjacency {
    pub fn new(edges: &[Edge]) -> Self {
        let mut s = Self::default();
        for (i, e) in edges.iter().enumerate() {
            s.incoming.entry(e.target.clone()).or_default().push(i);
            s.outgoing.entry(e.source.clone()).or_default().push(i)
        }
        s
    }
    pub fn walk(
        &self,
        graph: &Graph,
        focus: &str,
        depth: usize,
        direction: &str,
    ) -> (Vec<Node>, Vec<Edge>, HashMap<String, usize>) {
        self.walk_parts(&graph.nodes, &graph.edges, focus, depth, direction)
    }
    pub fn walk_parts(
        &self,
        nodes: &[Node],
        graph_edges: &[Edge],
        focus: &str,
        depth: usize,
        direction: &str,
    ) -> (Vec<Node>, Vec<Edge>, HashMap<String, usize>) {
        let mut distance = HashMap::from([(focus.to_owned(), 0)]);
        let mut queue = VecDeque::from([focus.to_owned()]);
        let mut edges = HashSet::new();
        while let Some(id) = queue.pop_front() {
            let level = distance[&id];
            if level >= depth {
                continue;
            }
            for i in self
                .outgoing
                .get(&id)
                .into_iter()
                .flatten()
                .filter(|_| direction != "in")
                .chain(
                    self.incoming
                        .get(&id)
                        .into_iter()
                        .flatten()
                        .filter(|_| direction != "out"),
                )
            {
                let e = &graph_edges[*i];
                edges.insert(*i);
                let other = if e.source == id { &e.target } else { &e.source };
                if !distance.contains_key(other) {
                    distance.insert(other.clone(), level + 1);
                    queue.push_back(other.clone())
                }
            }
        }
        let nodes = nodes
            .iter()
            .filter(|n| distance.contains_key(&n.id))
            .cloned()
            .collect();
        let edges = graph_edges
            .iter()
            .enumerate()
            .filter(|(i, _)| edges.contains(i))
            .map(|(_, e)| e.clone())
            .collect();
        (nodes, edges, distance)
    }
}
#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Counts {
    pub incoming: usize,
    pub outgoing: usize,
}
pub fn counts(graph: &Graph, focus: &str) -> BTreeMap<String, Counts> {
    let mut result = BTreeMap::new();
    for e in &graph.edges {
        let entry = result
            .entry(source_path(&e.file))
            .or_insert_with(Counts::default);
        entry.incoming += usize::from(e.target == focus);
        entry.outgoing += usize::from(e.source == focus);
    }
    result
}
pub fn hierarchy(data: &Graph, declared: &[Edge], doc: &Document) -> Graph {
    let mut edges = declared.to_vec();
    if doc.link.kind.as_deref() == Some("dimension")
        && !edges
            .iter()
            .any(|e| e.source == data.root || e.target == data.root)
    {
        for kind in ["broader", "narrower"] {
            for l in doc
                .related
                .as_ref()
                .and_then(|rs| rs.get(kind))
                .into_iter()
                .flatten()
                .filter(|l| {
                    l.nearest != Some(false)
                        && l.link
                            .extra
                            .get("access")
                            .or(l.extra.get("access"))
                            .is_none_or(|a| a.as_array().is_none_or(|a| a.is_empty()))
                })
            {
                if let Some(n) = data.nodes.iter().find(|n| {
                    l.link.path.is_some()
                        && (n.link.path == l.link.path
                            || n.aliases.contains(l.link.path.as_ref().unwrap()))
                        || l.link.reference.is_some() && n.link.reference == l.link.reference
                }) {
                    if n.id == data.root {
                        continue;
                    }
                    let (source, target) = if kind == "broader" {
                        (data.root.clone(), n.id.clone())
                    } else {
                        (n.id.clone(), data.root.clone())
                    };
                    edges.push(Edge {
                        id: format!("subtype:{source}:{target}"),
                        source,
                        target,
                        file: l
                            .link
                            .definition
                            .as_ref()
                            .map(|d| d.path.clone())
                            .unwrap_or_else(|| "Без файла".into()),
                        link: Link {
                            name: "⊆".into(),
                            ..Link::default()
                        },
                        ..Edge::default()
                    })
                }
            }
        }
    }
    let hidden: HashSet<_> = data
        .nodes
        .iter()
        .filter(|n| {
            !n.link.named.unwrap_or(n.link.path.is_some())
                && matches!(
                    n.link.operator.as_deref(),
                    Some("union" | "intersection" | "product" | "not" | "difference")
                )
        })
        .map(|n| n.id.clone())
        .collect();
    let nodes: Vec<_> = data
        .nodes
        .iter()
        .filter(|n| !hidden.contains(&n.id))
        .cloned()
        .collect();
    let ids: HashSet<_> = nodes.iter().map(|n| n.id.clone()).collect();
    let adjacency = Adjacency::new(&edges);
    let mut projected = Vec::new();
    for n in &nodes {
        let mut queue = VecDeque::from([(n.id.clone(), None::<String>)]);
        let mut seen = HashSet::from([n.id.clone()]);
        while let Some((id, file)) = queue.pop_front() {
            for &i in adjacency.outgoing.get(&id).into_iter().flatten() {
                let e = &edges[i];
                if e.target == n.id || !seen.insert(e.target.clone()) {
                    continue;
                }
                let file = file.clone().unwrap_or_else(|| e.file.clone());
                if hidden.contains(&e.target) {
                    queue.push_back((e.target.clone(), Some(file)))
                } else if ids.contains(&e.target) {
                    projected.push(Edge {
                        id: format!("subtype:{}:{}", n.id, e.target),
                        source: n.id.clone(),
                        target: e.target.clone(),
                        file,
                        link: Link {
                            name: "⊆".into(),
                            description: Some("Подмножество".into()),
                            ..Link::default()
                        },
                        ..Edge::default()
                    })
                }
            }
        }
    }
    let adjacency = Adjacency::new(&projected);
    let reduced = projected
        .iter()
        .filter(|edge| {
            let mut queue: VecDeque<_> = adjacency
                .outgoing
                .get(&edge.source)
                .into_iter()
                .flatten()
                .map(|i| projected[*i].target.clone())
                .filter(|t| t != &edge.target)
                .collect();
            let mut seen = HashSet::new();
            while let Some(id) = queue.pop_front() {
                if id == edge.target {
                    return false;
                }
                if !seen.insert(id.clone()) {
                    continue;
                }
                queue.extend(
                    adjacency
                        .outgoing
                        .get(&id)
                        .into_iter()
                        .flatten()
                        .map(|i| projected[*i].target.clone()),
                );
            }
            true
        })
        .cloned()
        .collect();
    Graph {
        root: data.root.clone(),
        nodes,
        edges: reduced,
        ..Graph::default()
    }
}
pub fn saved_dimension(link: &Link, doc: &Document) -> Document {
    if let Some(saved) = link.reference.as_ref().and_then(|r| doc.references.get(r)) {
        let mut out = saved.clone();
        out.references = doc.references.clone();
        return out;
    }
    fn structure(l: &Link) -> Value {
        let children: Vec<_> = l
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut child = structure(p);
                if let Some(field) = l.field_names.get(i) {
                    child["field"] = json!(field)
                }
                child
            })
            .collect();
        json!({"dimension":l,"operation":l.operator.as_ref().or(l.kind.as_ref()).map(|s|s.as_str()).unwrap_or("dimension"),"literal":l.literal,"children":children})
    }
    let mut out = Document {
        link: link.clone(),
        types: vec![link.clone()],
        type_label: link.name.clone(),
        references: doc.references.clone(),
        ..Document::default()
    };
    out.link.kind = Some("dimension".into());
    out.link.extra.extend([
        ("version".into(), json!(1)),
        ("functions".into(), json!([])),
        ("commonFunctions".into(), json!([])),
        ("scope".into(), json!({"coverage":"expression-signature"})),
        ("structure".into(), structure(link)),
    ]);
    out.link.description=out.link.description.or_else(||Some("Тип текущего выражения. Для полного описания можно открыть его объявление в текущем проекте.".into()));
    out
}
pub fn select(
    doc: &Document,
    reference: Option<&str>,
    member: Option<&str>,
    dimension: Option<&str>,
    component: Option<&str>,
) -> Result<Document, crate::CoreError> {
    let mut target = reference
        .map(|r| {
            doc.references
                .get(r)
                .cloned()
                .ok_or("Связанный объект недоступен. Откройте исходное выражение заново.")
        })
        .transpose()?
        .unwrap_or_else(|| doc.clone());
    if let Some(member) = member {
        fn find(d: &Document, m: &str) -> Option<Document> {
            if d.link.extra.get("member").and_then(Value::as_str) == Some(m) {
                return Some(d.clone());
            }
            d.metrics.iter().find_map(|d| find(d, m))
        }
        target = find(&target, member).ok_or("Описание этой метрики не найдено")?;
    }
    target.references = doc.references.clone();
    if let Some(part) = dimension {
        let link = match part {
            "result" => target.result(),
            "domain" => target
                .source
                .clone()
                .ok_or("Тип размерности недоступен. Откройте исходное выражение заново.")?,
            _ => return Err("Некорректная размерность метрики".into()),
        };
        target = saved_dimension(&link, &target)
    }
    if let Some(component) = component {
        let mut link = target.result();
        for index in component.split('.') {
            let i = index
                .parse::<usize>()
                .map_err(|_| "Некорректный компонент множества")?;
            if i == 0 {
                return Err("Некорректный компонент множества".into());
            }
            link = link
                .parts
                .get(i - 1)
                .cloned()
                .ok_or("Компонент множества недоступен. Откройте исходное выражение заново.")?;
        }
        target = saved_dimension(&link, &target)
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_metric_keeps_canonical_target_with_redundant_literal_in_inspection() {
        let number = json!({"name":"Number","path":"types.Number"});
        let product = |parts: Value| json!({"name":"Money","kind":"product","operator":"product","fieldNames":["amount","currency"],"parts":[parts,{"name":"USD","path":"base.USD"}]});
        let canonical = product(number.clone());
        let expanded = product(
            json!({"name":"0 | Number","kind":"union","operator":"union","parts":[{"name":"0","kind":"literal","literal":0,"literalBase":"types.Number"},number]}),
        );
        let project: Graph = serde_json::from_value(json!({
            "root":"Items","nodes":[{"id":"Items","name":"Items","path":"dimensions.Items"},{"id":"money", "name":canonical["name"],"kind":canonical["kind"],"operator":canonical["operator"],"fieldNames":canonical["fieldNames"],"parts":canonical["parts"]}],
            "edges":[{"id":"total","name":"total","semanticId":"same-result-formula","source":"Items","target":"money"}]
        })).unwrap();
        let doc: Document = serde_json::from_value(json!({
            "name":"Items","path":"dimensions.Items","kind":"dimension","types":[{"name":"Items","path":"dimensions.Items"}],
            "metrics":[{"name":"total","kind":"metric","semanticId":"same-result-formula","types":[expanded]}]
        })).unwrap();
        let result = merge(&doc, "", &project, None, None);
        assert_eq!(
            result
                .edges
                .iter()
                .filter(|edge| edge.link.name == "total")
                .count(),
            1
        );
        assert_eq!(
            result
                .edges
                .iter()
                .find(|edge| edge.link.name == "total")
                .unwrap()
                .target,
            "money"
        );
        assert!(!result
            .nodes
            .iter()
            .any(|node| node.link.name == "0 | Number"));
    }
    #[test]
    fn canonical_snapshot_keeps_applications_of_partial_metrics() {
        let project: Graph = serde_json::from_value(json!({
            "root":"A", "nodes":[
                {"id":"A","name":"A","path":"A"},
                {"id":"B","name":"B","path":"B"},
                {"id":"C","name":"C","path":"C"}
            ], "edges":[{"id":"decl:C.value","name":"value","path":"C.value","source":"C","target":"B"}]
        })).unwrap();
        let doc: Document = serde_json::from_value(json!({
            "name":"A","path":"A","kind":"dimension","types":[{"name":"A","path":"A"}],
            "metrics":[{"name":"value","path":"A.value","kind":"metric","applicability":"partial","types":[{"name":"B","path":"B"}]}]
        })).unwrap();
        let frozen = merge(&doc, "/q/frozen", &project, None, None);
        assert!(!frozen
            .edges
            .iter()
            .any(|e| e.source == "A" && e.target == "B"));
        let current = merge_current(&doc, "/q/frozen", &project, None, None);
        let application = current
            .edges
            .iter()
            .find(|e| e.source == "A" && e.target == "B")
            .unwrap();
        assert_eq!(application.url.as_deref(), Some("/m/A.value?inspect=1"));
        assert!(current
            .edges
            .iter()
            .any(|e| e.id == "decl:C.value" && e.source == "C"));
        assert_eq!(current.nodes.iter().filter(|n| n.id == "A").count(), 1);
    }
}

fn equal(engine: &TypeWire, a: &str, b: &str) -> Result<bool, crate::CoreError> {
    Ok(engine.subtype(a, b)? && engine.subtype(b, a)?)
}

// Canonicalize equal aliases and close set structure before drawing graph cards.
pub(super) fn graph_nodes(
    engine: &TypeWire,
    roots: &[String],
    paths: &HashMap<String, String>,
) -> Result<Value, crate::CoreError> {
    let mut nodes = Vec::<Value>::new();
    let mut mapping = serde_json::Map::new();
    // Probe only this graph's closure. An engine may contain several projects
    // or prior editor requests; unrelated nominal types must not grow the index.
    let mut atoms = Vec::new();
    let mut pending = roots.to_vec();
    let mut visited = HashSet::new();
    while let Some(key) = pending.pop() {
        if !visited.insert(key.clone()) {
            continue;
        }
        let node = engine.node(&key)?;
        if node.tag == "atom" {
            atoms.push(key);
        }
        if engine.node(&node.primitive).is_ok() {
            pending.push(node.primitive.clone());
        }
        pending.extend(
            [node.parent.clone(), node.left.clone(), node.right.clone()]
                .into_iter()
                .filter(|s| !s.is_empty()),
        );
        pending.extend(node.parts.clone());
        pending.extend(node.fields.clone().into_iter().map(|f| f.dtype));
    }
    atoms.sort();
    let mut buckets: HashMap<Option<String>, Vec<usize>> = HashMap::new();
    fn add(
        engine: &TypeWire,
        original: &str,
        paths: &HashMap<String, String>,
        nodes: &mut Vec<Value>,
        mapping: &mut serde_json::Map<String, Value>,
        atoms: &[String],
        buckets: &mut HashMap<Option<String>, Vec<usize>>,
    ) -> Result<(), crate::CoreError> {
        if mapping.contains_key(original) {
            return Ok(());
        }
        let mut t = original.to_owned();
        while !paths.contains_key(&t) && engine.node(&t)?.tag == "union" {
            let mut equivalent = None;
            for part in engine.node(&t)?.parts.clone() {
                if equal(engine, &t, &part)? {
                    equivalent = Some(part);
                    break;
                }
            }
            if let Some(part) = equivalent {
                t = part;
            } else {
                break;
            }
        }
        if let Some(id) = mapping.get(&t).cloned() {
            mapping.insert(original.into(), id);
            return Ok(());
        }
        let mut discriminator = None;
        for atom in atoms {
            if !engine.disjoint(&t, atom)? {
                discriminator = Some(atom.clone());
                break;
            }
        }
        for index in buckets.get(&discriminator).into_iter().flatten() {
            let node = &nodes[*index];
            if equal(engine, &t, node["type"].as_str().unwrap())? {
                mapping.insert(original.into(), node["id"].clone());
                mapping.insert(t, node["id"].clone());
                return Ok(());
            }
        }
        let id = paths.get(&t).cloned()
            .unwrap_or_else(|| format!("type:{}", nodes.len() + 1));
        mapping.insert(original.into(), json!(id));
        mapping.insert(t.clone(), json!(id));
        buckets.entry(discriminator).or_default().push(nodes.len());
        nodes.push(json!({"id":id,"type":t,"path":paths.get(&t)}));
        Ok(())
    }
    for root in roots {
        add(
            engine,
            root,
            paths,
            &mut nodes,
            &mut mapping,
            &atoms,
            &mut buckets,
        )?;
    }
    let mut index = 0;
    while index < nodes.len() {
        let n = engine.node(nodes[index]["type"].as_str().unwrap())?;
        let parts = match n.tag.as_str() {
            "union" | "intersection" => n.parts.clone(),
            "product" => {
                if n.fields.is_empty() {
                    vec![n.left.clone(), n.right.clone()]
                } else {
                    n.fields.clone().into_iter().map(|f| f.dtype).collect()
                }
            }
            "refinement" | "not" => vec![n.parent.clone()],
            "literal" => vec![n.primitive.clone()],
            _ => Vec::new(),
        };
        for part in parts {
            add(
                engine,
                &part,
                paths,
                &mut nodes,
                &mut mapping,
                &atoms,
                &mut buckets,
            )?;
        }
        index += 1;
    }
    Ok(json!({"nodes":nodes,"mapping":mapping}))
}

pub(super) fn lattice(engine: &TypeWire, types: &[&str]) -> Result<Vec<(usize, usize)>, crate::CoreError> {
    // Outgoing/incoming bitsets make the intermediate-node test wordwise.
    // Each relation is evaluated once; reverse inclusion shares the result.
    let words = types.len().div_ceil(64);
    let mut outgoing = vec![vec![0u64; words]; types.len()];
    let mut incoming = vec![vec![0u64; words]; types.len()];
    for a in 0..types.len() {
        for b in a + 1..types.len() {
            let (left, right) = (types[a], types[b]);
            let ab = engine.subtype(left, right)?;
            let ba = engine.subtype(right, left)?;
            let edge = if ab && !ba {
                Some((a, b))
            } else if ba && !ab {
                Some((b, a))
            } else {
                None
            };
            if let Some((from, to)) = edge {
                outgoing[from][to / 64] |= 1 << (to % 64);
                incoming[to][from / 64] |= 1 << (from % 64);
            }
        }
    }
    let mut edges = Vec::new();
    for a in 0..types.len() {
        for b in 0..types.len() {
            if outgoing[a][b / 64] & (1 << (b % 64)) != 0
                && !outgoing[a]
                    .iter()
                    .zip(&incoming[b])
                    .any(|(out, input)| out & input != 0)
            {
                edges.push((a, b));
            }
        }
    }
    Ok(edges)
}

#[cfg(test)]
mod type_graph_tests {
    use super::*;
    use crate::semantic_plan::{
        identity::{BaseIdentity, NominalDeclKey},
        Type,
    };
    #[test]
    fn graph_index_does_not_treat_storage_primitive_names_as_type_edges() {
        let dtype = crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Number);
        let dtype = dtype.wire_key().unwrap();
        let paths = HashMap::from([(dtype.clone(), "base.A".to_owned())]);
        let result = graph_nodes(&TypeWire::default(), &[dtype], &paths).unwrap();
        assert_eq!(result["nodes"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn lattice_reduces_transitive_edges() {
        let nominal = |name: &str| Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "lattice".into(),
            name: name.into(),
        }));
        let a = nominal("A");
        let ab = a.union(&nominal("B")).unwrap();
        let types = [a, ab, Type::any()].map(|dtype| dtype.wire_key().unwrap());
        let edges = lattice(&TypeWire::default(), &types.each_ref().map(String::as_str)).unwrap();
        assert_eq!(edges, [(0, 1), (1, 2)]);
    }
    #[test]
    fn bitset_lattice_crosses_word_boundaries_and_retains_only_immediate_edges() {
        let engine = TypeWire::default();
        let mut types = Vec::new();
        let mut previous = Type::empty();
        for i in 0..70 {
            let atom = Type::Base(BaseIdentity::Declared(NominalDeclKey { namespace: "lattice".into(), name: format!("a{i}") }));
            previous = previous.union(&atom).unwrap();
            types.push(previous.wire_key().unwrap());
        }
        let types: Vec<_> = types.iter().map(String::as_str).collect();
        let edges = lattice(&engine, &types).unwrap();
        assert_eq!(edges.len(), 69);
        for (i, edge) in edges.into_iter().enumerate() {
            assert_eq!(edge, (i, i + 1));
        }
    }
}
