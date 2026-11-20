//! Transient selected-Name cycle checking. No graph, SCC or proof is retained.
use super::selection::{MetricKey, SelectionCondition};
use super::*;
use crate::storage::CellNameKey;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Cell(CellId),
    Metric {
        key: MetricKey,
        binding: CellNameKey,
        cell: CellId,
    },
}
#[derive(Default)]
struct Search {
    next: usize,
    marks: BTreeMap<Node, (usize, usize)>,
    active: BTreeSet<Node>,
    stack: Vec<Node>,
    components: Vec<BTreeSet<Node>>,
}
impl Evaluator {
    fn cycle_metric(
        key: &CellNameKey,
        cell: &CellId,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Option<Node>> {
        let (formula, value) = fetch(cell)?;
        let Some((namespace, name)) = key.member() else {
            return Ok(None);
        };
        let domain = if let Some(domain) = key.domain() {
            Some(domain.to_string())
        } else if let Some(dtype) = Self::metric_shape(cell, &mut *fetch)? {
            Some(dtype.domain.hash()?)
        } else if let StaticType::Set(dtype) = value.r#type {
            Some(dtype.hash()?)
        } else if let Some(condition) = formula.operation.condition() {
            condition
                .metrics()
                .into_iter()
                .find(|metric| {
                    key.member().is_some_and(|(namespace, name)| {
                        namespace.address() == metric.namespace && name == metric.name
                    })
                })
                .map(|metric| metric.domain)
        } else {
            None
        };
        Ok(domain.map(|domain| Node::Metric {
            key: MetricKey {
                namespace: namespace.address().into_owned(),
                name: name.into(),
                domain,
            },
            binding: key.clone(),
            cell: cell.clone(),
        }))
    }
    fn cycle_neighbors(
        &mut self,
        node: &Node,
        name: &mut impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Vec<Node>> {
        let mut out = BTreeSet::new();
        match node {
            Node::Metric { binding, cell, .. } => {
                // The diagnostic shape is independent of the original address:
                // a non-metric Name can still participate in an alias cycle.
                let sources = name(binding)?
                    .into_iter()
                    .filter(|binding| binding.cell == *cell)
                    .filter_map(|binding| binding.source)
                    .collect::<BTreeSet<_>>();
                if sources.is_empty() {
                    out.insert(Node::Cell(cell.clone()));
                } else {
                    for source in sources {
                        for binding in name(&source)? {
                            if let Some(node) = Self::cycle_metric(&source, &binding.cell, fetch)? {
                                out.insert(node);
                            }
                        }
                    }
                }
            }
            Node::Cell(cell) => {
                let (mut formula, _) = fetch(cell)?;
                if formula.operation.is_lookup() {
                    formula.operation.set_condition(None);
                    if let Some(CellInput::Cell(receiver)) = formula.inputs.first() {
                        out.insert(Node::Cell(receiver.clone()));
                    }
                    let selected = self.select_candidates(&formula, &mut *name, &mut *fetch)?;
                    for (key, cell) in selected.names {
                        if let Some(node) = Self::cycle_metric(&key, &cell, fetch)? {
                            out.insert(node);
                        }
                    }
                } else {
                    out.extend(formula.inputs.into_iter().filter_map(|input| {
                        if let CellInput::Cell(cell) = input {
                            Some(Node::Cell(cell))
                        } else {
                            None
                        }
                    }));
                }
            }
        }
        Ok(out.into_iter().collect())
    }
    // Diagnostic witness order uses semantic MetricKeys, never Cell hashes
    // (which themselves contain the rejection condition being constructed).
    fn cycle_metric_neighbors(
        &mut self,
        node: &Node,
        component: &BTreeSet<Node>,
        name: &mut impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Vec<Node>> {
        let mut pending = self.cycle_neighbors(node, name, fetch)?;
        let mut seen = BTreeSet::new();
        let mut metrics = BTreeSet::new();
        while let Some(next) = pending.pop() {
            if !component.contains(&next) {
                continue;
            }
            match next {
                Node::Metric { .. } => {
                    metrics.insert(next);
                }
                Node::Cell(_) => {
                    if seen.insert(next.clone()) {
                        pending.extend(self.cycle_neighbors(&next, name, fetch)?);
                    }
                }
            }
        }
        Ok(metrics.into_iter().collect())
    }
    pub(super) fn name_cycle_condition(
        &mut self,
        selected: &[(CellNameKey, CellId)],
        name: &mut impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Option<SelectionCondition>> {
        fn visit<F, G>(
            evaluator: &mut Evaluator,
            node: Node,
            name: &mut F,
            fetch: &mut G,
            search: &mut Search,
        ) -> Result<()>
        where
            F: FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
            G: FnMut(&CellId) -> Result<(CellFormula, Completed)>,
        {
            let index = search.next;
            search.next += 1;
            search.marks.insert(node.clone(), (index, index));
            search.active.insert(node.clone());
            search.stack.push(node.clone());
            for next in evaluator.cycle_neighbors(&node, name, fetch)? {
                if !search.marks.contains_key(&next) {
                    visit(evaluator, next.clone(), name, fetch, search)?;
                    let low = search.marks[&next].1;
                    search.marks.get_mut(&node).unwrap().1 = search.marks[&node].1.min(low);
                } else if search.active.contains(&next) {
                    let low = search.marks[&next].0;
                    search.marks.get_mut(&node).unwrap().1 = search.marks[&node].1.min(low);
                }
            }
            if search.marks[&node].0 == search.marks[&node].1 {
                let mut component = BTreeSet::new();
                loop {
                    let entry = search.stack.pop().ok_or("missing active name-cycle node")?;
                    search.active.remove(&entry);
                    let end = entry == node;
                    component.insert(entry);
                    if end {
                        break;
                    }
                }
                if (component.len() > 1
                    || evaluator
                        .cycle_neighbors(&node, name, fetch)?
                        .contains(&node))
                    && component
                        .iter()
                        .any(|node| matches!(node, Node::Metric { .. }))
                {
                    search.components.push(component);
                }
            }
            Ok(())
        }
        fn path<F, G>(
            evaluator: &mut Evaluator,
            start: &Node,
            end: &Node,
            component: &BTreeSet<Node>,
            name: &mut F,
            fetch: &mut G,
        ) -> Result<Vec<Node>>
        where
            F: FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
            G: FnMut(&CellId) -> Result<(CellFormula, Completed)>,
        {
            let mut queue = VecDeque::from([start.clone()]);
            let mut parent = BTreeMap::<Node, Option<Node>>::from([(start.clone(), None)]);
            while let Some(node) = queue.pop_front() {
                if &node == end {
                    let mut result = vec![node.clone()];
                    let mut current = node;
                    while let Some(Some(previous)) = parent.get(&current) {
                        result.push(previous.clone());
                        current = previous.clone();
                    }
                    result.reverse();
                    return Ok(result);
                }
                for next in evaluator.cycle_metric_neighbors(&node, component, name, fetch)? {
                    if !parent.contains_key(&next) {
                        parent.insert(next.clone(), Some(node.clone()));
                        queue.push_back(next);
                    }
                }
            }
            Err(crate::CoreError::Internal(
                "selected SCC has no diagnostic chain".into(),
            ))
        }
        fn canonical(mut cycle: Vec<MetricKey>) -> Vec<MetricKey> {
            if cycle.first() == cycle.last() {
                cycle.pop();
            }
            if cycle.is_empty() {
                return cycle;
            }
            let mut best = cycle.clone();
            for index in 1..cycle.len() {
                let rotated = cycle[index..]
                    .iter()
                    .chain(&cycle[..index])
                    .cloned()
                    .collect::<Vec<_>>();
                if rotated < best {
                    best = rotated;
                }
            }
            best.push(best[0].clone());
            best
        }
        let mut roots = BTreeSet::new();
        for (key, cell) in selected {
            if let Some(node) = Self::cycle_metric(key, cell, fetch)? {
                roots.insert(node);
            }
        }
        let mut search = Search::default();
        for root in roots {
            if !search.marks.contains_key(&root) {
                visit(self, root, name, fetch, &mut search)?;
            }
        }
        let mut cycles = BTreeSet::new();
        for component in search.components {
            let metrics = component
                .iter()
                .filter(|node| matches!(node, Node::Metric { .. }))
                .cloned()
                .collect::<Vec<_>>();
            let root = metrics.first().ok_or("cyclic component without metric")?;
            for metric in &metrics {
                let walk = if metric == root {
                    let next = self
                        .cycle_metric_neighbors(root, &component, name, fetch)?
                        .into_iter()
                        .next()
                        .ok_or("cyclic metric without edge")?;
                    let mut walk = vec![root.clone()];
                    walk.extend(path(self, &next, root, &component, name, fetch)?);
                    walk
                } else {
                    let mut walk = path(self, root, metric, &component, name, fetch)?;
                    walk.extend(
                        path(self, metric, root, &component, name, fetch)?
                            .into_iter()
                            .skip(1),
                    );
                    walk
                };
                let keys = walk
                    .into_iter()
                    .filter_map(|node| {
                        if let Node::Metric { key, .. } = node {
                            Some(key)
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>();
                if !keys.is_empty() {
                    cycles.insert(canonical(keys));
                }
            }
        }
        Ok(
            (!cycles.is_empty()).then(|| SelectionCondition::RejectedNameCycle {
                cycles: cycles.into_iter().collect(),
            }),
        )
    }
}
