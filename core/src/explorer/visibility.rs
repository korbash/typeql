use super::model::*;
use serde::Serialize;
#[cfg(test)]
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_resolution_keeps_enabled_aliases_and_rejects_disabled_declarations() {
        let nodes: Vec<Node> = serde_json::from_value(json!([{
            "id": "base.Item", "name": "Item", "path": "base.Item",
            "aliases": ["reports.SoldItems"],
            "declarations": [
                {"name":"Item", "path":"base.Item", "definition":{"path":"lua/base/items.lua","line":2}},
                {"name":"SoldItems", "path":"reports.SoldItems", "definition":{"path":"lua/reports/sold.lua","line":3}}
            ]
        }])).unwrap();
        let alias = Link {
            name: "SoldItems".into(),
            path: Some("reports.SoldItems".into()),
            ..Link::default()
        };
        let all = Visibility::new(&nodes, None, &HashSet::new()).resolve(&alias);
        assert_eq!(all.candidates.len(), 2);
        assert!(!all.conflict);
        let disabled = HashSet::from(["lua/base/items.lua".into()]);
        let enabled = Visibility::new(&nodes, None, &disabled).resolve(&alias);
        assert_eq!(enabled.candidates.len(), 1);
        assert_eq!(
            enabled.candidates[0].path.as_deref(),
            Some("reports.SoldItems")
        );
        assert!(!enabled.conflict);
    }
}

pub fn names<K: Eq + std::hash::Hash>(
    items: &[Link],
    order: &[String],
    identity: impl Fn(&Link) -> K,
    scope: impl Fn(&Link) -> String,
) -> Vec<Link> {
    let priority: HashMap<_, _> = order
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    let mut groups: Vec<(Link, Vec<Export>, usize)> = Vec::new();
    let mut ids = HashMap::new();
    for item in items {
        let mut aliases: Vec<_> = item
            .exports
            .iter()
            .filter(|e| priority.contains_key(e.namespace.as_str()))
            .cloned()
            .collect();
        aliases.sort_by_key(|e| priority[e.namespace.as_str()]);
        if !item.exports.is_empty() && aliases.is_empty() {
            continue;
        }
        let rank = aliases
            .first()
            .map(|e| priority[e.namespace.as_str()])
            .unwrap_or(usize::MAX);
        let key = identity(item);
        if let Some(&i) = ids.get(&key) {
            let prev: &mut (Link, Vec<Export>, usize) = &mut groups[i];
            prev.1.extend(aliases);
            if rank < prev.2 {
                prev.0 = item.clone();
                prev.2 = rank
            }
        } else {
            ids.insert(key, groups.len());
            groups.push((item.clone(), aliases, rank));
        }
    }
    let mut result: Vec<_> = groups
        .into_iter()
        .map(|(mut item, aliases, _)| {
            let mut unique: Vec<Export> = Vec::new();
            let mut ids = HashMap::new();
            for a in aliases {
                let key = a.identity();
                if let Some(&i) = ids.get(&key) {
                    unique[i] = a
                } else {
                    ids.insert(key, unique.len());
                    unique.push(a)
                }
            }
            unique.sort_by_key(|a| priority[a.namespace.as_str()]);
            if item.saved.is_none() || !unique.is_empty() {
                item.namespace = unique.first().map(|a| a.namespace.clone());
            }
            item.display_name = Some(
                unique
                    .first()
                    .map(|a| a.name.clone())
                    .unwrap_or_else(|| item.name.clone()),
            );
            item.name_aliases = Some(unique);
            item
        })
        .collect();
    for qualify in [false, true] {
        let mut counts = HashMap::new();
        for item in &result {
            *counts
                .entry((scope(item), item.label().to_owned()))
                .or_insert(0usize) += 1;
        }
        for item in &mut result {
            if counts[&(scope(item), item.label().to_owned())] > 1 {
                if !qualify {
                    if let Some(ns) = &item.namespace {
                        item.display_name = Some(format!("{ns}.{}", item.label()));
                    }
                } else if let Some(a) = item
                    .name_aliases
                    .as_ref()
                    .and_then(|a| a.first())
                    .filter(|a| a.path.is_some())
                {
                    item.display_name = Some(
                        a.path
                            .as_ref()
                            .unwrap()
                            .trim_start_matches("namespaces.")
                            .into(),
                    );
                }
            }
        }
    }
    result
}
fn declarations(node: &Node, all: bool) -> Vec<Link> {
    let entries = if !node.declarations.is_empty() {
        node.declarations.clone()
    } else if node.link.path.is_some() {
        vec![node.link.clone()]
    } else {
        vec![]
    };
    entries
        .into_iter()
        .filter(|d| all || d.type_alias != Some(false))
        .collect()
}
#[derive(Clone, Default, Serialize)]
pub struct Resolution {
    pub known: bool,
    pub conflict: bool,
    pub candidates: Vec<Link>,
}
#[derive(Clone)]
pub struct Visibility {
    pub resolutions: HashMap<String, Resolution>,
    pub declarations: HashMap<String, Vec<Link>>,
    pub identities: HashMap<String, String>,
}
fn labels(link: &Link) -> Vec<String> {
    let mut labels = vec![link.name.clone()];
    labels.extend(link.exports.iter().map(|e| e.name.clone()));
    labels
}
impl Visibility {
    pub fn new(nodes: &[Node], order: Option<&[String]>, disabled: &HashSet<String>) -> Self {
        let mut result = Self {
            resolutions: HashMap::new(),
            declarations: HashMap::new(),
            identities: HashMap::new(),
        };
        for node in nodes {
            result
                .identities
                .insert(format!("id:{}", node.id), node.id.clone());
            for p in node
                .link
                .path
                .iter()
                .chain(node.aliases.iter())
                .chain(node.declarations.iter().flat_map(|d| {
                    d.path
                        .iter()
                        .chain(d.exports.iter().filter_map(|e| e.path.as_ref()))
                }))
                .chain(node.link.exports.iter().filter_map(|e| e.path.as_ref()))
            {
                result
                    .identities
                    .entry(format!("path:{p}"))
                    .or_insert_with(|| node.id.clone());
            }
            if let Some(r) = &node.link.reference {
                result
                    .identities
                    .insert(format!("ref:{r}"), node.id.clone());
            }
        }
        if let Some(order) = order {
            let all = |catalog: bool| {
                nodes
                    .iter()
                    .flat_map(|n| {
                        declarations(n, catalog)
                            .into_iter()
                            .filter(|d| {
                                d.exports.is_empty()
                                    || d.exports.iter().any(|e| order.contains(&e.namespace))
                            })
                            .map(|mut d| {
                                d.type_id = Some(n.id.clone());
                                d
                            })
                    })
                    .collect::<Vec<_>>()
            };
            let selected = names(
                &all(false),
                order,
                |d| d.type_id.clone().unwrap(),
                |_| String::new(),
            );
            for node in nodes {
                let candidates = selected
                    .iter()
                    .filter(|d| d.type_id.as_ref() == Some(&node.id))
                    .cloned()
                    .map(|mut d| {
                        d.name = d.label().into();
                        d
                    })
                    .collect();
                result.resolutions.insert(
                    node.id.clone(),
                    Resolution {
                        known: node.link.path.is_some() || !node.declarations.is_empty(),
                        conflict: false,
                        candidates,
                    },
                );
            }
            for mut d in all(true) {
                d.name = d.label().into();
                result
                    .declarations
                    .entry(d.type_id.clone().unwrap())
                    .or_default()
                    .push(d);
            }
        } else {
            // Ambiguity is an equivalence class of visible names, computed once,
            // including all equal-type aliases rather than per card/render.
            let all: Vec<_> = nodes
                .iter()
                .map(|n| {
                    (
                        n,
                        declarations(n, false)
                            .into_iter()
                            .filter(|d| {
                                !disabled.contains(&source_path(
                                    d.definition.as_ref().map(|d| d.path.as_str()).unwrap_or(""),
                                ))
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            for node in nodes {
                let mut wanted: HashSet<_> = labels(&node.link)
                    .into_iter()
                    .chain(declarations(node, false).iter().flat_map(labels))
                    .collect();
                let mut selected = Vec::new();
                let mut seen = HashSet::new();
                loop {
                    let mut changed = false;
                    for (n, ds) in &all {
                        if n.id != node.id
                            && !ds
                                .iter()
                                .flat_map(labels)
                                .any(|label| wanted.contains(&label))
                        {
                            continue;
                        }
                        for d in ds {
                            let labels = labels(d);
                            for name in labels {
                                changed |= wanted.insert(name);
                            }
                            if let Some(path) = &d.path {
                                if seen.insert(path.clone()) {
                                    let mut d = d.clone();
                                    d.type_id = Some(n.id.clone());
                                    selected.push(d);
                                }
                            }
                        }
                    }
                    if !changed {
                        break;
                    }
                }
                selected.sort_by(|a, b| a.path.cmp(&b.path));
                let conflict = selected
                    .iter()
                    .map(|d| d.type_id.as_deref().unwrap())
                    .collect::<HashSet<_>>()
                    .len()
                    > 1;
                result.resolutions.insert(
                    node.id.clone(),
                    Resolution {
                        known: node.link.path.is_some() || !node.declarations.is_empty(),
                        conflict,
                        candidates: selected,
                    },
                );
                result.declarations.insert(
                    node.id.clone(),
                    declarations(node, true)
                        .into_iter()
                        .filter(|d| {
                            !disabled.contains(&source_path(
                                d.definition.as_ref().map(|d| d.path.as_str()).unwrap_or(""),
                            ))
                        })
                        .map(|mut d| {
                            d.type_id = Some(node.id.clone());
                            d
                        })
                        .collect(),
                );
            }
        }
        result
    }
    pub fn id(&self, link: &Link) -> Option<&String> {
        link.path
            .as_ref()
            .and_then(|p| self.identities.get(&format!("path:{p}")))
            .or_else(|| {
                link.reference
                    .as_ref()
                    .and_then(|r| self.identities.get(&format!("ref:{r}")))
            })
            .or_else(|| {
                link.explicit_id
                    .as_ref()
                    .and_then(|i| self.identities.get(&format!("id:{i}")))
            })
    }
    pub fn resolve(&self, link: &Link) -> Resolution {
        self.id(link)
            .and_then(|id| self.resolutions.get(id))
            .cloned()
            .unwrap_or_default()
    }
    pub fn available(&self, id: &str) -> bool {
        self.resolutions.get(id).is_none_or(|r| {
            !r.known
                || r.candidates
                    .iter()
                    .any(|c| c.type_id.as_deref() == Some(id))
        })
    }
    pub fn node(&self, node: &Node, namespace: bool) -> Node {
        let mut out = node.clone();
        let Some(r) = self.resolutions.get(&node.id).filter(|r| r.known) else {
            return out;
        };
        let candidate = r
            .candidates
            .iter()
            .find(|c| c.type_id.as_ref() == Some(&node.id))
            .filter(|_| namespace || r.candidates.len() == 1);
        out.type_conflict = Some(r.conflict);
        out.declaration_count = Some(r.candidates.len());
        out.url = candidate.and_then(|c| c.path.as_ref().map(|p| model_url(p)));
        out.link.definition = candidate.and_then(|c| c.definition.clone());
        out.link.name_aliases = candidate.and_then(|c| c.name_aliases.clone());
        if let Some(c) = candidate {
            out.link.name = c.name.clone();
            out.link.path = c.path.clone().or(out.link.path);
            out.link.description = c.description.clone().or(out.link.description);
        }
        out
    }
}
pub fn missing(
    nodes: &[Node],
    edges: &[Edge],
    enabled: &[String],
    available: &[String],
) -> Vec<String> {
    let endpoints: HashSet<_> = edges
        .iter()
        .flat_map(|e| [e.source.as_str(), e.target.as_str()])
        .collect();
    let mut missing: Vec<HashSet<String>> = nodes
        .iter()
        .filter(|n| endpoints.contains(n.id.as_str()))
        .filter_map(|n| {
            let ds = declarations(n, false);
            if ds.iter().any(|d| {
                d.exports.is_empty() || d.exports.iter().any(|e| enabled.contains(&e.namespace))
            }) {
                return None;
            }
            let namespaces: HashSet<_> = ds
                .iter()
                .flat_map(|d| d.exports.iter().map(|e| e.namespace.clone()))
                .collect();
            (!namespaces.is_empty()).then_some(namespaces)
        })
        .collect();
    let mut result = Vec::new();
    while !missing.is_empty() {
        let mut best = None;
        let mut count = 0;
        for ns in available {
            if enabled.contains(ns) || result.contains(ns) {
                continue;
            }
            let c = missing.iter().filter(|names| names.contains(ns)).count();
            if c > count {
                count = c;
                best = Some(ns.clone())
            }
        }
        let Some(ns) = best else { break };
        missing.retain(|names| !names.contains(&ns));
        result.push(ns);
    }
    result
}
pub fn filter(
    doc: &Document,
    vis: &Visibility,
    order: Option<&[String]>,
    disabled: &HashSet<String>,
    edges: &[Edge],
) -> Document {
    let mut out = doc.clone();
    let enabled = |l: &Link| {
        let file = l
            .definition
            .as_ref()
            .map(|d| d.path.as_str())
            .or_else(|| {
                edges
                    .iter()
                    .find(|e| e.link.path.is_some() && e.link.path == l.path)
                    .map(|e| e.file.as_str())
            })
            .unwrap_or("");
        !disabled.contains(&source_path(file))
    };
    let select = |items: Vec<Link>| {
        if let Some(order) = order {
            let items: Vec<_> = items
                .into_iter()
                .map(|mut l| {
                    if l.saved.is_some() {
                        return l;
                    }
                    l.exports.extend(l.name_aliases.clone().unwrap_or_default());
                    if let Some(id) = &l.semantic_id {
                        l.exports.extend(
                            edges
                                .iter()
                                .filter(|e| e.link.semantic_id.as_ref() == Some(id))
                                .flat_map(|e| e.link.exports.clone()),
                        );
                    }
                    l
                })
                .collect();
            names(&items, order, Link::identity, |_| String::new())
        } else {
            items.into_iter().filter(&enabled).collect()
        }
    };
    let documents = |items: &[Document]| {
        let selected = select(items.iter().map(|d| d.link.clone()).collect());
        let mut documents = HashMap::new();
        for doc in items {
            documents.entry(doc.link.identity()).or_insert(doc);
        }
        selected
            .into_iter()
            .filter_map(|l| {
                let mut doc = (*documents.get(&l.identity())?).clone();
                doc.link = l;
                Some(doc)
            })
            .collect::<Vec<_>>()
    };
    out.metrics = documents(&doc.metrics);
    out.callables = doc.callables.as_ref().map(|ds| documents(ds));
    out.scope_groups = doc.scope_groups.as_ref().map(|gs| {
        gs.iter()
            .map(|g| ScopeGroup {
                key: g.key.clone(),
                title: g.title.clone(),
                metrics: select(g.metrics.clone()),
            })
            .collect()
    });
    out.related = doc.related.as_ref().map(|rs| {
        rs.iter()
            .map(|(kind, items)| {
                let mut groups: Vec<(String, Related)> = vec![];
                for item in items {
                    let r = vis.resolve(&item.link);
                    if r.known && r.candidates.is_empty() {
                        continue;
                    }
                    if !r.known {
                        if let Some(order) = order {
                            if !item.link.exports.is_empty()
                                && !item
                                    .link
                                    .exports
                                    .iter()
                                    .any(|e| order.contains(&e.namespace))
                            {
                                continue;
                            }
                        } else if !enabled(&item.link) {
                            continue;
                        }
                    }
                    let mut ids: Vec<_> = r
                        .candidates
                        .iter()
                        .map(|c| {
                            if order.is_some() {
                                c.type_id.clone().unwrap_or_default()
                            } else {
                                c.path.clone().unwrap_or_default()
                            }
                        })
                        .collect();
                    ids.sort();
                    let key = if r.known {
                        ids.join("|")
                    } else {
                        item.link
                            .path
                            .as_ref()
                            .or(item.link.reference.as_ref())
                            .unwrap_or(&item.link.name)
                            .clone()
                    };
                    let previous = groups.iter().position(|(k, _)| k == &key);
                    let mut merged = item.clone();
                    let mut metrics = previous
                        .map(|i| groups[i].1.metrics.clone())
                        .unwrap_or_default();
                    if order.is_some() || enabled(&item.link) {
                        metrics.extend(item.metrics.clone())
                    }
                    merged.metrics = select(metrics);
                    if previous.is_some_and(|i| groups[i].1.nearest == Some(true))
                        || item.nearest == Some(true)
                    {
                        merged.nearest = Some(true)
                    }
                    if let Some(i) = previous {
                        groups[i].1 = merged
                    } else {
                        groups.push((key, merged))
                    }
                }
                (kind.clone(), groups.into_iter().map(|(_, v)| v).collect())
            })
            .collect::<BTreeMap<_, _>>()
    });
    out
}
