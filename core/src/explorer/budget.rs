//! Limits for the saved Explorer response, applied to its presentation fields.
use super::{
    model::{Document, Edge, Link, Node},
    navigation::{Entry, Tree},
    ExplorerDocument,
};
use serde::Serialize;
use std::{collections::BTreeMap, io};

const NODES: usize = 512;
const EDGES: usize = 2048;
const BYTES: usize = 2 * 1024 * 1024;
const TEXT_BYTES: usize = 16 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Truncation {
    omitted: usize,
    omitted_bytes: usize,
    max_nodes: usize,
    max_edges: usize,
    max_bytes: usize,
}

#[derive(Default)]
struct ByteCount(usize);
impl io::Write for ByteCount {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 += data.len();
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encoded_size(packet: &ExplorerDocument) -> Result<usize, crate::CoreError> {
    let mut count = ByteCount::default();
    serde_json::to_writer(&mut count, packet)
        .map_err(|error| crate::CoreError::Internal(format!("Explorer response: {error}")))?;
    Ok(count.0)
}

struct Budget {
    divisor: usize,
    omitted: usize,
}
impl Budget {
    fn vec<'a, T>(&mut self, items: &'a mut Vec<T>, max: usize) -> &'a mut [T] {
        let limit = max / self.divisor;
        self.omitted += items.len().saturating_sub(limit);
        items.truncate(limit);
        items
    }

    fn map<'a, K: Ord, V>(
        &mut self,
        items: &'a mut BTreeMap<K, V>,
    ) -> impl Iterator<Item = &'a mut V> {
        let limit = EDGES / self.divisor;
        while items.len() > limit {
            items.pop_last();
            self.omitted += 1;
        }
        items.values_mut()
    }

    fn text(&mut self, text: &mut String) {
        let limit = (TEXT_BYTES / self.divisor).max(256);
        if text.len() > limit {
            text.truncate(text.floor_char_boundary(limit));
            self.omitted += 1;
        }
    }

    fn link(&mut self, link: &mut Link) {
        if let Some(description) = &mut link.description {
            self.text(description);
        }
        for part in self.vec(&mut link.parts, EDGES) {
            self.link(part);
        }
        self.vec(&mut link.field_names, EDGES);
        self.vec(&mut link.exports, EDGES);
        if let Some(aliases) = &mut link.name_aliases {
            self.vec(aliases, EDGES);
        }
        for functions in [&mut link.functions, &mut link.common_functions]
            .into_iter()
            .flatten()
        {
            self.vec(functions, EDGES);
        }
        if let Some(access) = &mut link.access {
            self.vec(access, EDGES);
        }
    }

    fn document(&mut self, doc: &mut Document) {
        self.link(&mut doc.link);
        self.text(&mut doc.type_label);
        if let Some(formula) = &mut doc.formula {
            let before = self.omitted;
            self.text(&mut formula.code);
            self.vec(&mut formula.dependencies, EDGES);
            formula.truncated |= self.omitted != before;
        }
        // A partial Lua statement is not the declaration's source code.
        if doc
            .source_code
            .as_ref()
            .is_some_and(|source| source.code.len() > TEXT_BYTES / self.divisor)
        {
            doc.source_code = None;
            self.omitted += 1;
        }
        for link in self.vec(&mut doc.types, EDGES.max(self.divisor)) {
            self.link(link);
        }
        for metric in self.vec(&mut doc.metrics, EDGES) {
            self.document(metric);
        }
        if let Some(callables) = &mut doc.callables {
            for callable in self.vec(callables, EDGES) {
                self.document(callable);
            }
        }
        if let Some(link) = &mut doc.source {
            self.link(link);
        }
        for reference in self.map(&mut doc.references) {
            self.document(reference);
        }
        if let Some(related) = &mut doc.related {
            // RelatedModels has four required keys. Only the lists may shrink.
            for items in related.values_mut() {
                for item in self.vec(items, EDGES) {
                    self.link(&mut item.link);
                    for metric in self.vec(&mut item.metrics, EDGES) {
                        self.link(metric);
                    }
                }
            }
        }
        if let Some(groups) = &mut doc.scope_groups {
            for group in self.vec(groups, EDGES) {
                for metric in self.vec(&mut group.metrics, EDGES) {
                    self.link(metric);
                }
            }
        }
    }

    fn entry(&mut self, entry: &mut Entry) {
        for metric in self.vec(&mut entry.metrics, EDGES) {
            self.entry(metric);
        }
    }

    fn tree(&mut self, tree: &mut Tree) {
        if let Some(entry) = &mut tree.entry {
            self.entry(entry);
        }
        for child in self.vec(&mut tree.children, EDGES) {
            self.tree(child);
        }
    }

    fn node(&mut self, node: &mut Node) {
        self.link(&mut node.link);
        self.vec(&mut node.aliases, EDGES);
        self.vec(&mut node.component_ids, EDGES);
        for declaration in self.vec(&mut node.declarations, EDGES) {
            self.link(declaration);
        }
    }

    fn edges(&mut self, edges: &mut Vec<Edge>) {
        for edge in self.vec(edges, EDGES) {
            self.link(&mut edge.link);
        }
    }

    fn packet(&mut self, packet: &mut ExplorerDocument) {
        self.document(&mut packet.document.document);
        for space in self.vec(&mut packet.resource.namespaces, NODES) {
            if let Some(description) = &mut space.description {
                self.text(description);
            }
            for entry in self.vec(&mut space.exports, EDGES) {
                self.entry(entry);
            }
        }
        let Some(view) = &mut packet.view else { return };
        let graph = &mut view.view;
        let drawing = &mut graph.drawing;
        let protected = [&packet.root, &graph.root, &graph.focus, &graph.context];
        let max_nodes = NODES / self.divisor;
        if drawing.nodes.len() > max_nodes {
            // Reserve room for the focus and roots before cutting component nodes.
            drawing
                .nodes
                .sort_by_key(|node| !protected.contains(&&node.id));
        }
        let required = drawing
            .nodes
            .iter()
            .take_while(|node| protected.contains(&&node.id))
            .count();
        for node in self.vec(&mut drawing.nodes, NODES.max(required * self.divisor)) {
            self.node(node);
        }
        let contains = |id: &str| drawing.nodes.iter().any(|node| node.id == id);
        let original = drawing.edges.len();
        drawing
            .edges
            .retain(|edge| contains(&edge.source) && contains(&edge.target));
        self.omitted += original - drawing.edges.len();
        self.edges(&mut drawing.edges);
        self.edges(&mut graph.connections);
        let original = drawing.groups.len();
        drawing
            .groups
            .retain(|group| contains(&group.source) && contains(&group.target));
        self.omitted += original - drawing.groups.len();
        for group in self.vec(&mut drawing.groups, EDGES) {
            self.edges(&mut group.metrics);
        }
        graph.layout_ids.retain(|id| contains(id));
        for nodes in [&mut graph.choices, &mut graph.containers] {
            for node in self.vec(nodes, NODES) {
                self.node(node);
            }
        }
        for files in [
            &mut graph.files,
            &mut graph.graph_files,
            &mut graph.blocked_files,
        ] {
            self.vec(files, EDGES);
        }
        self.map(&mut graph.counts).for_each(drop);
        self.map(&mut graph.namespace_tree_counts).for_each(drop);
        for metrics in self.map(&mut graph.namespace_metrics) {
            self.edges(&mut metrics.visible);
            self.edges(&mut metrics.additions);
        }
        self.document(&mut view.scope.document);
        for resolution in self.map(&mut view.scope.resolutions) {
            for link in self.vec(&mut resolution.candidates, EDGES) {
                self.link(link);
            }
        }
        for declarations in self.map(&mut view.scope.declarations) {
            for link in self.vec(declarations, EDGES) {
                self.link(link);
            }
        }
        self.map(&mut view.scope.identities).for_each(drop);
        self.map(&mut view.scope.navigation.counts).for_each(drop);
        for trees in self.map(&mut view.scope.navigation.trees) {
            for tree in self.vec(trees, EDGES) {
                self.tree(tree);
            }
        }
    }
}

pub(super) fn apply(packet: &mut ExplorerDocument) -> Result<(), crate::CoreError> {
    let original = encoded_size(packet)?;
    let mut budget = Budget {
        divisor: 1,
        omitted: 0,
    };
    let mut size;
    loop {
        budget.packet(packet);
        size = encoded_size(packet)?;
        if size <= BYTES - 2048 {
            break;
        }
        if budget.divisor <= EDGES {
            budget.divisor *= 2;
        } else {
            let mut removed = usize::from(packet.document.document.cell_formula.take().is_some());
            if let Some(view) = &mut packet.view {
                removed += usize::from(view.scope.document.cell_formula.take().is_some());
            }
            if removed == 0 {
                return Err(crate::CoreError::Limit(
                    "Explorer response metadata exceeds byte budget".into(),
                ));
            }
            budget.omitted += removed;
        }
    }
    if budget.omitted > 0 {
        if let Some(view) = &mut packet.view {
            view.view.drawing.omitted += budget.omitted;
        }
        packet.truncation = Some(Truncation {
            omitted: budget.omitted,
            omitted_bytes: original.saturating_sub(size),
            max_nodes: NODES,
            max_edges: EDGES,
            max_bytes: BYTES,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::model::{Document, Link};

    #[test]
    fn bounds_wide_presentations_deterministically_and_preserves_root() {
        let open = || {
            let doc = Document {
                link: Link {
                    name: "first".into(),
                    ..Default::default()
                },
                metrics: (0..5000)
                    .map(|i| Document {
                        link: Link {
                            name: i.to_string(),
                            description: Some("λ".repeat(2000)),
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            };
            crate::explorer::open(doc, "", "1", None, None).unwrap()
        };
        let packet = open();
        assert!(encoded_size(&packet).unwrap() <= BYTES);
        assert_eq!(packet.document.document.link.name, "first");
        assert!(packet.truncation.as_ref().unwrap().omitted > 0);
        assert_eq!(
            serde_json::to_vec(&packet).unwrap(),
            serde_json::to_vec(&open()).unwrap()
        );
    }
}
