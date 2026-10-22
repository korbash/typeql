//! Namespace navigation counts are identities, not row counts. Aliases of the
//! same formula/function contribute once, including across files and imports.
use super::model::{source_path, Definition};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<Definition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export_definition: Option<Definition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metrics: Vec<Entry>,
}
#[derive(Clone, Default, Deserialize)]
pub struct Space {
    pub name: String,
    #[serde(default)]
    pub exports: Vec<Entry>,
}
#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Members {
    pub metrics: BTreeSet<String>,
    pub functions: BTreeSet<String>,
}
impl Members {
    fn add(&mut self, entry: &Entry) {
        if entry.kind.as_deref() == Some("function") {
            self.functions.insert(
                entry
                    .semantic_id
                    .as_ref()
                    .or(entry.path.as_ref())
                    .unwrap_or(&entry.name)
                    .clone(),
            );
            return;
        }
        if entry.kind.as_deref().is_none_or(|k| k == "metric") {
            if let Some(id) = &entry.semantic_id {
                self.metrics.insert(id.clone());
            }
        }
        for metric in &entry.metrics {
            if let Some(id) = &metric.semantic_id {
                self.metrics.insert(id.clone());
            }
        }
    }
    fn merge(&mut self, other: &Self) {
        self.metrics.extend(other.metrics.clone());
        self.functions.extend(other.functions.clone());
    }
    fn counts(&self, visible: &Self, graph: Option<&BTreeSet<String>>) -> Counts {
        Counts {
            metric_count: self.metrics.len(),
            function_count: self.functions.len(),
            hidden_metric_count: self.metrics.difference(&visible.metrics).count(),
            hidden_function_count: self.functions.difference(&visible.functions).count(),
            graph_metric_count: graph.map(|ids| self.metrics.intersection(ids).count()),
        }
    }
}
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub metric_count: usize,
    pub function_count: usize,
    pub hidden_metric_count: usize,
    pub hidden_function_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graph_metric_count: Option<usize>,
}
#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Tree {
    pub key: String,
    pub name: String,
    pub kind: String,
    pub children: Vec<Tree>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<Entry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(flatten)]
    pub counts: Counts,
    #[serde(skip)]
    members: Members,
}
fn folders<'a>(
    roots: &'a mut Vec<Tree>,
    parts: &[&str],
    namespace: &str,
    file: &str,
) -> &'a mut Vec<Tree> {
    let Some((part, rest)) = parts.split_first() else {
        return roots;
    };
    let key = format!("{namespace}/{part}");
    let i = roots.iter().position(|n| n.key == key).unwrap_or_else(|| {
        roots.push(Tree {
            key: key.clone(),
            name: (*part).into(),
            kind: if rest.is_empty() { "file" } else { "folder" }.into(),
            source: (rest.is_empty() && file != "Без файла").then(|| file.into()),
            ..Tree::default()
        });
        roots.len() - 1
    });
    folders(&mut roots[i].children, rest, &key, file)
}
fn summarize(nodes: &mut [Tree], visible: &Members, graph: Option<&BTreeSet<String>>) -> Members {
    nodes.sort_by(|a, b| {
        (a.kind != "folder")
            .cmp(&(b.kind != "folder"))
            .then(a.name.cmp(&b.name))
    });
    let mut all = Members::default();
    for node in nodes {
        let mut members = summarize(&mut node.children, visible, graph);
        if let Some(entry) = &node.entry {
            members.add(entry)
        }
        node.counts = members.counts(visible, graph);
        node.members = members.clone();
        all.merge(&members);
    }
    all
}
pub fn tree(space: &Space, visible: &Members, graph: Option<&BTreeSet<String>>) -> Vec<Tree> {
    let mut roots = Vec::new();
    for entry in &space.exports {
        let file = source_path(
            entry
                .export_definition
                .as_ref()
                .or(entry.definition.as_ref())
                .map(|d| d.path.as_str())
                .unwrap_or("Без файла"),
        );
        let file = if file.is_empty() {
            "Без файла".into()
        } else {
            file
        };
        let path = file
            .strip_prefix("lua/")
            .and_then(|path| path.split_once('/').map(|(_, path)| path))
            .unwrap_or(&file);
        let path = path.strip_prefix("semantic/").unwrap_or(path);
        let parts: Vec<_> = path.split('/').collect();
        let children = folders(&mut roots, &parts, &space.name, &file);
        let mut link = entry.clone();
        link.metrics.clear();
        let metrics = if entry.kind.as_deref() == Some("metric") {
            vec![]
        } else {
            entry
                .metrics
                .iter()
                .map(|m| Tree {
                    key: m.path.clone().unwrap_or_else(|| m.name.clone()),
                    name: m.name.clone(),
                    kind: "metric".into(),
                    entry: Some(m.clone()),
                    ..Tree::default()
                })
                .collect()
        };
        children.push(Tree {
            key: entry
                .path
                .clone()
                .unwrap_or_else(|| format!("{}/{}", space.name, entry.name)),
            name: entry.name.clone(),
            kind: "export".into(),
            entry: Some(link),
            children: metrics,
            ..Tree::default()
        });
    }
    summarize(&mut roots, visible, graph);
    roots
}
fn select(nodes: &[Tree], query: &str) -> Vec<Tree> {
    nodes
        .iter()
        .filter_map(|n| {
            if format!("{} {}", n.name, n.source.as_deref().unwrap_or(""))
                .to_lowercase()
                .contains(query)
            {
                return Some(n.clone());
            }
            let children = select(&n.children, query);
            if children.is_empty() {
                None
            } else {
                let mut n = n.clone();
                n.children = children;
                Some(n)
            }
        })
        .collect()
}
#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Navigation {
    pub visible: Members,
    pub counts: BTreeMap<String, Counts>,
    pub trees: BTreeMap<String, Vec<Tree>>,
}
impl Navigation {
    pub fn new(namespaces: &[Value], order: &[String]) -> Self {
        let spaces: Vec<Space> = namespaces
            .iter()
            .filter_map(|v| serde_json::from_value(v.clone()).ok())
            .collect();
        let mut members = BTreeMap::new();
        for s in &spaces {
            let mut m = Members::default();
            for e in &s.exports {
                m.add(e);
            }
            members.insert(s.name.clone(), m);
        }
        let mut visible = Members::default();
        for ns in order {
            if let Some(m) = members.get(ns) {
                visible.merge(m)
            }
        }
        let counts = members
            .iter()
            .map(|(n, m)| (n.clone(), m.counts(&visible, None)))
            .collect();
        let trees = spaces
            .iter()
            .map(|s| (s.name.clone(), tree(s, &visible, None)))
            .collect();
        Self {
            visible,
            counts,
            trees,
        }
    }
    pub fn payload(&self) -> Value {
        json!({"visible":self.visible,"counts":self.counts,"trees":self.trees})
    }
    pub fn graph_counts(
        &self,
        metrics: &BTreeMap<String, super::views::NamespaceMetrics>,
        order: &[String],
    ) -> BTreeMap<String, usize> {
        fn counts(nodes: &[Tree], ids: &BTreeSet<String>, out: &mut BTreeMap<String, usize>) {
            for n in nodes {
                out.insert(n.key.clone(), n.members.metrics.intersection(ids).count());
                counts(&n.children, ids, out);
            }
        }
        let mut out = BTreeMap::new();
        for (ns, trees) in &self.trees {
            let ids = metrics
                .get(ns)
                .map(|m| {
                    if order.contains(ns) {
                        &m.visible
                    } else {
                        &m.additions
                    }
                })
                .into_iter()
                .flatten()
                .filter_map(|e| e.link.semantic_id.clone())
                .collect();
            counts(trees, &ids, &mut out);
        }
        out
    }
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    match request["method"].as_str().unwrap_or("") {
        "namespace_visibility" => {
            let ns = request["namespaces"]
                .as_array()
                .ok_or("missing namespaces")?;
            let order: Vec<String> = serde_json::from_value(request["enabled"].clone())
                .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
            let navigation = Navigation::new(ns, &order);
            Ok(json!({"visible":navigation.visible,"counts":navigation.counts}))
        }
        "namespace_tree" => {
            let space: Space = serde_json::from_value(request["namespace"].clone())
                .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
            let visible: Members = serde_json::from_value(
                request
                    .get("visible")
                    .cloned()
                    .unwrap_or(json!({"metrics":[],"functions":[]})),
            )
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
            let graph = request
                .get("graphMetrics")
                .map(|v| {
                    serde_json::from_value::<BTreeSet<String>>(v.clone())
                        .map_err(|e| crate::CoreError::Invalid(e.to_string()))
                })
                .transpose()?;
            let tree = tree(&space, &visible, graph.as_ref());
            let query = request["query"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let own = [
                space.name.as_str(),
                request["namespace"]["title"].as_str().unwrap_or(""),
                request["namespace"]["description"].as_str().unwrap_or(""),
            ]
            .join(" ")
            .to_lowercase();
            Ok(json!(if query.is_empty() || own.contains(&query) {
                tree
            } else {
                select(&tree, &query)
            }))
        }
        _ => Err("unknown namespace navigation operation".into()),
    }
}
