//! Selected-Name cycle checking shares settled vertices during a build wave.
use super::selection::{MetricKey, SelectionCondition};
use super::*;
use crate::storage::CellNameKey;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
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
    run: u64,
    entered: Vec<Node>,
    stack: Vec<usize>,
    edges: BTreeMap<Node, Arc<[Node]>>,
    components: Vec<BTreeSet<Node>>,
}

#[derive(Default)]
pub(crate) struct Visits {
    run: u64,
    marks: BTreeMap<Node, Mark>,
    neighbors: BTreeMap<Node, Neighbors>,
}

struct Neighbors {
    epoch: Option<u64>,
    watched: Vec<(CellNameKey, u64)>,
    edges: Arc<[Node]>,
    dynamic: bool,
}

impl Neighbors {
    fn current(&self, epoch: Option<u64>) -> bool {
        !self.dynamic
            || self.epoch == epoch
            || crate::context::with(|context| {
                self.watched
                    .iter()
                    .all(|(key, revision)| context.store.watch_cycle_name(key) == *revision)
            })
    }
}

impl Visits {
    fn settled(&self, node: &Node, epoch: Option<u64>) -> Option<bool> {
        let dependency = self.marks.get(node)?.settled?;
        match dependency {
            None => Some(false),
            Some(dependency) if Some(dependency) == epoch => Some(true),
            Some(_) => None,
        }
    }
}

struct Mark {
    run: u64,
    index: usize,
    active: bool,
    dynamic: bool,
    /// Acyclic at the given name generation, or independent of names.
    settled: Option<Option<u64>>,
}
impl Evaluator {
    /// Lua declarations use short-lived evaluators against the same draft.
    /// Share only DFS work on current cells, never an in-flight wave overlay.
    /// An interrupted search drops its scratch state with the evaluator.
    pub(crate) fn select_declaration(mut self, formula: &CellFormula) -> Result<Selection> {
        crate::context::with(|context| {
            let store = &context.store;
            store.swap_draft_visits(&mut self.cycle_visits);
            let decision = self.select_decision(
                formula,
                |key| store.cell_selector_bindings(key),
                store.fetch(),
            )?;
            store.swap_draft_visits(&mut self.cycle_visits);
            Ok(decision)
        })
    }

    fn cycle_metric(
        &mut self,
        key: &CellNameKey,
        cell: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Node>> {
        let Some((namespace, name)) = key.member() else {
            return Ok(None);
        };
        let domain = if let Some(domain) = key.domain() {
            // A failed declaration may be temporarily keyed by its input
            // CellId. That address is not a proven declaration domain and
            // must not change the identity of the cycle on every retarget.
            Some(
                crate::semantic_plan::domains::Domain::metric_cell(cell, &mut *fetch)?
                    .map(|_| domain.to_string()),
            )
        } else if let Some(dtype) = self.metric_shape(cell, &mut *fetch)? {
            Some(Some(dtype.domain.hash()?))
        } else {
            let (formula, value) = fetch.read(cell)?;
            if let StaticType::Set(dtype) = value.r#type {
                Some(Some(dtype.hash()?))
            } else if let Some(condition) = formula.operation.condition() {
                condition
                    .metrics()
                    .into_iter()
                    .find(|metric| {
                        key.member().is_some_and(|(namespace, name)| {
                            namespace == &metric.namespace && name == metric.name
                        })
                    })
                    .map(|metric| metric.domain)
            } else {
                None
            }
        };
        Ok(domain.map(|domain| Node::Metric {
            key: MetricKey {
                namespace: namespace.clone(),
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
        fetch: &mut dyn crate::storage::ReadCells,
        epoch: Option<u64>,
    ) -> Result<(Arc<[Node]>, bool)> {
        crate::interrupt::count_work(crate::interrupt::WorkKind::NameCycleVisits);
        if let Some(cached) = self.cycle_visits.neighbors.get_mut(node) {
            if cached.current(epoch) {
                cached.epoch = epoch;
                return Ok((cached.edges.clone(), cached.dynamic));
            }
        }
        let mut out = Vec::new();
        let mut watched = BTreeSet::new();
        let dynamic = match node {
            Node::Metric { binding, cell, .. } => {
                // The diagnostic shape is independent of the original address:
                // a non-metric Name can still participate in an alias cycle.
                watched.insert(binding.clone());
                let sources = name(binding)?
                    .into_iter()
                    .filter(|binding| binding.cell == *cell)
                    .filter_map(|binding| binding.source)
                    .collect::<BTreeSet<_>>();
                if sources.is_empty() {
                    out.push(Node::Cell(*cell));
                } else {
                    for source in sources {
                        watched.insert(source.clone());
                        for binding in name(&source)? {
                            if let Some(node) = self.cycle_metric(&source, &binding.cell, fetch)? {
                                out.push(node);
                            }
                        }
                    }
                }
                true
            }
            Node::Cell(cell) => {
                let mut formula = fetch.cell(cell)?.formula.clone();
                let fixed_member = matches!(&formula.operation, Operation::Member(member)
                    if member.projection || member.scope.is_none());
                let named_value = matches!(formula.operation, Operation::NamedValue { .. });
                if formula.operation.is_lookup() {
                    formula.operation.set_condition(None);
                    // A NamedValue stores its last selection in the first
                    // slot. Only member and interface reads have a receiver.
                    if !named_value {
                        if let Some(CellInput::Cell(receiver)) = formula.inputs.first() {
                            out.push(Node::Cell(*receiver));
                        }
                    }
                    if !fixed_member {
                        let selected = self.select_candidates(&formula, None, &mut *name, &mut *fetch)?;
                        watched.extend(selected.formula.inputs.iter().filter_map(|input| {
                            match input {
                                CellInput::Name(key) => Some(key.clone()),
                                CellInput::Cell(_) => None,
                            }
                        }));
                        for (key, cell) in selected.names {
                            if let Some(node) = self.cycle_metric(&key, &cell, fetch)? {
                                out.push(node);
                            } else if named_value {
                                out.push(Node::Cell(cell));
                            }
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
                formula.operation.is_lookup() && !fixed_member
            }
        };
        out.sort_unstable();
        out.dedup();
        let edges: Arc<[Node]> = out.into();
        if !dynamic || epoch.is_some() {
            // The selector's checked keys are enough to reuse this vertex
            // across changes to unrelated Names. Reachability still uses the
            // current graph, with the same edges for search and diagnostics.
            let watched = if watched.is_empty() {
                Vec::new()
            } else {
                crate::context::with(|context| {
                    watched
                        .into_iter()
                        .map(|key| {
                            let revision = context.store.watch_cycle_name(&key);
                            (key, revision)
                        })
                        .collect()
                })
            };
            self.cycle_visits.neighbors.insert(
                node.clone(),
                Neighbors { epoch, watched, edges: edges.clone(), dynamic },
            );
        }
        Ok((edges, dynamic))
    }
    // Diagnostic witness order uses semantic MetricKeys, never Cell hashes
    // (which themselves contain the rejection condition being constructed).
    fn cycle_metric_neighbors(
        node: &Node,
        component: &BTreeSet<Node>,
        edges: &BTreeMap<Node, Arc<[Node]>>,
    ) -> Vec<Node> {
        let mut pending = edges[node].to_vec();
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
                        pending.extend(edges[&next].iter().cloned());
                    }
                }
            }
        }
        metrics.into_iter().collect()
    }
    pub(super) fn name_cycle_condition(
        &mut self,
        selected: &[(CellNameKey, CellId)],
        name: &mut impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<SelectionCondition>> {
        // Tarjan's active component stack outlives individual DFS frames.
        // Store both on the heap: an alias path can span the whole model.
        struct Frame {
            index: usize,
            neighbors: Arc<[Node]>,
            next: usize,
            low: usize,
            dynamic: bool,
        }

        fn enter(
            evaluator: &mut Evaluator,
            node: Node,
            name: &mut impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
            fetch: &mut dyn crate::storage::ReadCells,
            search: &mut Search,
            epoch: Option<u64>,
        ) -> Result<Frame> {
            let (neighbors, dynamic) = evaluator.cycle_neighbors(&node, name, fetch, epoch)?;
            let index = search.entered.len();
            evaluator.cycle_visits.marks.insert(
                node.clone(),
                Mark {
                    run: search.run,
                    index,
                    active: true,
                    dynamic,
                    settled: None,
                },
            );
            search.entered.push(node);
            search.stack.push(index);
            Ok(Frame {
                index,
                neighbors,
                next: 0,
                low: index,
                dynamic,
            })
        }

        fn path(
            start: &Node,
            end: &Node,
            edges: &BTreeMap<Node, Vec<Node>>,
        ) -> Result<Vec<Node>> {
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
                for next in &edges[&node] {
                    if !parent.contains_key(next) {
                        parent.insert(next.clone(), Some(node.clone()));
                        queue.push_back(next.clone());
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
        crate::interrupt::charge(0)?;
        let mut roots = BTreeSet::new();
        for (key, cell) in selected {
            if let Some(node) = self.cycle_metric(key, cell, fetch)? {
                roots.insert(node);
            }
        }
        let epoch = self
            .rooted_names
            .map(|_| crate::context::with(|c| c.store.cycle_epoch()));
        self.cycle_visits.run = self.cycle_visits.run.wrapping_add(1);
        let mut search = Search {
            run: self.cycle_visits.run,
            ..Default::default()
        };
        let mut frames = Vec::new();
        for root in roots {
            let visited = self
                .cycle_visits
                .marks
                .get(&root)
                .is_some_and(|mark| mark.run == search.run);
            if visited || self.cycle_visits.settled(&root, epoch).is_some() {
                continue;
            }
            frames.push(enter(self, root, name, fetch, &mut search, epoch)?);
            while let Some(frame) = frames.last_mut() {
                if let Some(next) = frame.neighbors.get(frame.next) {
                    frame.next += 1;
                    crate::interrupt::charge(0)?;
                    if let Some(named) = self.cycle_visits.settled(next, epoch) {
                        frame.dynamic |= named;
                    } else if let Some(mark) = self
                        .cycle_visits
                        .marks
                        .get(next)
                        .filter(|mark| mark.run == search.run)
                    {
                        if mark.active {
                            frame.low = frame.low.min(mark.index);
                        }
                        frame.dynamic |= mark.dynamic;
                    } else {
                        let child = enter(self, next.clone(), name, fetch, &mut search, epoch)?;
                        frames.push(child);
                    }
                    continue;
                }

                let frame = frames.pop().expect("current name-cycle frame");
                let node = &search.entered[frame.index];
                self.cycle_visits.marks.get_mut(node).unwrap().dynamic = frame.dynamic;
                let self_loop = frame.neighbors.contains(node);
                search.edges.insert(node.clone(), frame.neighbors);
                // Only a tree edge propagates the child's low-link on return.
                if let Some(parent) = frames.last_mut() {
                    parent.low = parent.low.min(frame.low);
                    parent.dynamic |= frame.dynamic;
                }
                if frame.low != frame.index {
                    continue;
                }
                if !self_loop && search.stack.last() == Some(&frame.index) {
                    search.stack.pop();
                    self.cycle_visits.marks.get_mut(node).unwrap().active = false;
                    continue;
                }
                let mut component = BTreeSet::new();
                loop {
                    let index = search.stack.pop().ok_or("missing active name-cycle node")?;
                    let entry = &search.entered[index];
                    self.cycle_visits.marks.get_mut(entry).unwrap().active = false;
                    component.insert(entry.clone());
                    if index == frame.index {
                        break;
                    }
                }
                if component
                    .iter()
                    .any(|node| matches!(node, Node::Metric { .. }))
                {
                    search.components.push(component);
                }
            }
        }
        if search.components.is_empty() {
            for node in search.entered {
                let mark = self
                    .cycle_visits
                    .marks
                    .get_mut(&node)
                    .expect("visited cycle node");
                mark.settled = if mark.dynamic {
                    epoch.map(Some)
                } else {
                    Some(None)
                };
            }
            return Ok(None);
        }
        let mut cycles = BTreeSet::new();
        for component in search.components {
            let metrics = component
                .iter()
                .filter(|node| matches!(node, Node::Metric { .. }))
                .cloned()
                .collect::<Vec<_>>();
            let root = metrics.first().ok_or("cyclic component without metric")?;
            // A witness walks the same graph as the SCC search. In particular,
            // it must not repeat name selection for each step of each path.
            let edges = metrics
                .iter()
                .map(|metric| {
                    (
                        metric.clone(),
                        Self::cycle_metric_neighbors(metric, &component, &search.edges),
                    )
                })
                .collect::<BTreeMap<_, _>>();
            for metric in &metrics {
                let walk = if metric == root {
                    let next = edges[root].first().ok_or("cyclic metric without edge")?;
                    let mut walk = vec![root.clone()];
                    walk.extend(path(next, root, &edges)?);
                    walk
                } else {
                    let mut walk = path(root, metric, &edges)?;
                    walk.extend(path(metric, root, &edges)?.into_iter().skip(1));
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
