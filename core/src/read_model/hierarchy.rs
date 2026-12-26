//! Inclusion witnesses for the saved Explorer. Only follow constructors that
//! establish subset relations between populations, never arbitrary inputs.
use super::{CellId, CoreError, Key, Store};
use crate::{
    explorer::model::{Document, Edge, Graph, Link, LinkKind, Node, Related},
    lua_boundary::SetOperator,
    semantic_plan::values::StaticType,
    storage::{
        cell_operation::{Method, Operation},
        CellFormula, CellInput,
    },
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use typeql_protocol::protocol::SavedAddress;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inputs {
    Narrower,
    Broader,
}

fn inclusions(formula: &CellFormula) -> Option<(Inputs, &[CellInput])> {
    use Operation::*;
    let all = formula.inputs.as_slice();
    match formula.operation {
        OneOf
        | SetExpression {
            operator: SetOperator::PublicUnion,
            ..
        } => Some((Inputs::Narrower, all)),
        SetExpression {
            operator: SetOperator::Intersection,
            ..
        } => Some((Inputs::Broader, all)),
        // A predicate is not a parent. The receiver is always the first input.
        Dimension { .. }
        | Call {
            method: Method::Filter,
            ..
        } => Some((Inputs::Broader, all.get(..1)?)),
        _ => None,
    }
}

fn edges(
    store: &Store,
    root: CellId,
    names: &mut BTreeMap<CellId, Key>,
) -> Result<BTreeSet<(CellId, CellId)>, CoreError> {
    let mut edges = BTreeSet::new();
    for owner in names.keys().copied().collect::<Vec<_>>() {
        crate::interrupt::check()?;
        let cell = store.require_cell(&owner)?;
        let Some((direction, inputs)) = inclusions(&cell.formula) else {
            continue;
        };
        let mut pending = inputs.to_vec();
        let mut seen = BTreeSet::new();
        while let Some(input) = pending.pop() {
            let CellInput::Cell(input) = input else {
                continue;
            };
            if !seen.insert(input) {
                continue;
            }
            let operand = crate::history::unwrapped(input, &mut store.fetch())?;
            if let Some(key) = names.get_mut(&operand) {
                // Keep the spelling selected by this declaration, even when
                // another namespace also publishes the same population.
                if owner == root {
                    if let Operation::NamedValue {
                        key: selected @ Key::Object { .. },
                        ..
                    } = &store.require_cell(&input)?.formula.operation
                    {
                        if selected.public_export() {
                            *key = selected.clone();
                        }
                    }
                }
                if operand != owner {
                    edges.insert(match direction {
                        Inputs::Narrower => (operand, owner),
                        Inputs::Broader => (owner, operand),
                    });
                }
                continue;
            }
            // Cross anonymous syntax only in the same direction. If a union
            // contains A:filter(p), it need not contain the whole of A.
            let cell = store.require_cell(&operand)?;
            if let Some((next, children)) = inclusions(&cell.formula) {
                if next == direction {
                    pending.extend_from_slice(children);
                }
            }
        }
    }
    Ok(edges)
}

pub(super) fn populate(
    store: &Store,
    root: CellId,
    doc: &mut Document,
    graph: &mut Graph,
    disabled: &[String],
) -> Result<(), CoreError> {
    let disabled: BTreeSet<_> = disabled
        .iter()
        .map(|p| crate::explorer::model::source_path(p))
        .collect();
    let root = crate::history::unwrapped(root, &mut store.fetch())?;
    // Use exact declaration cells, not presentation names or static type
    // hashes. Two filters can have the same type and different populations.
    let mut names = BTreeMap::new();
    for (key, cell) in store.saved_object_cells() {
        if store
            .cell(&cell)
            .is_some_and(|c| matches!(c.result.r#type, StaticType::Set(_)))
        {
            let id = crate::history::unwrapped(cell, &mut store.fetch())?;
            names.entry(id).or_insert(key);
        }
    }
    let edges = edges(store, root, &mut names)?;
    let mut adjacent = BTreeMap::<_, Vec<_>>::new();
    for &(a, b) in &edges {
        adjacent.entry(a).or_default().push(b);
        adjacent.entry(b).or_default().push(a);
    }
    // Materialize links and declaration locations for this component only.
    let mut ids = BTreeMap::from([(root, graph.root.clone())]);
    let mut pending = VecDeque::from([root]);
    while let Some(id) = pending.pop_front() {
        for &next in adjacent.get(&id).into_iter().flatten() {
            if ids.contains_key(&next) {
                continue;
            }
            let key = &names[&next];
            let Some((namespace, name)) = key.member() else {
                continue;
            };
            let Some(binding) = store.published_name(key)? else {
                continue;
            };
            if !disabled.is_empty()
                && binding.metadata.definition().is_some_and(|site| {
                    disabled.contains(&crate::explorer::model::source_path(&site.path))
                })
            {
                continue;
            }
            if crate::history::unwrapped(binding.cell, &mut store.fetch())? != next {
                continue;
            }
            let address = SavedAddress {
                name: name.into(),
                namespace: namespace.to_string(),
                cell: store.resolved_id(&binding.cell)?.to_string(),
                domain: None,
            };
            if address.validate().is_err() {
                continue;
            }
            let node_id = format!("saved:{next}");
            let link = Link {
                name: name.into(),
                namespace: Some(address.namespace.clone()),
                display_name: Some(format!("{}.{name}", address.namespace)),
                saved: Some(address),
                reference: Some(node_id.clone()),
                semantic_id: Some(store.resolved_id(&binding.cell)?.to_string()),
                named: Some(true),
                kind: Some(LinkKind::Dimension),
                definition: binding.metadata.definition().cloned().map(Into::into),
                description: binding.metadata.doc().map(str::to_owned),
                ..Link::default()
            };
            graph.nodes.push(Node {
                id: node_id.clone(),
                url: crate::explorer::saved_url(&link),
                link,
                ..Node::default()
            });
            ids.insert(next, node_id);
            pending.push_back(next);
        }
    }
    let links: BTreeMap<_, _> = graph.nodes.iter().map(|n| (&n.id, &n.link)).collect();
    // The wire contract requires all four groups, including empty ones.
    let mut related: BTreeMap<_, _> = ["same", "broader", "narrower", "overlapping"]
        .map(|kind| (kind.to_owned(), Vec::new()))
        .into();
    for (a, b) in edges {
        let (Some(source), Some(target)) = (ids.get(&a), ids.get(&b)) else {
            continue;
        };
        if a == root || b == root {
            let (kind, other) = if a == root {
                ("broader", target)
            } else {
                ("narrower", source)
            };
            related.entry(kind.into()).or_default().push(Related {
                link: links[other].clone(),
                metrics: Vec::new(),
                nearest: None,
            });
        }
        graph.type_edges.push(Edge {
            source: source.clone(),
            target: target.clone(),
            file: links[source]
                .definition
                .as_ref()
                .map(|site| site.path.clone())
                .unwrap_or_default(),
            ..Edge::default()
        });
    }
    doc.related = Some(related);
    Ok(())
}
