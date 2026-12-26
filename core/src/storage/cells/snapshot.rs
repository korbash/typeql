//! Persist the selected definition once. A builder reader retains only the
//! lexical recipe and, if two operands collapse to the same definition,
//! the slots needed to restore their distinct bindings on the next save.
use super::*;
use std::collections::HashMap;

fn depth(inputs: &[Option<Arc<Cell>>]) -> Result<u32> {
    match inputs.iter().flatten().map(|cell| cell.result.depth).max() {
        Some(depth) => depth
            .checked_add(1)
            .ok_or_else(|| storage_error("formula depth overflow")),
        None => Ok(0),
    }
}

/// Row key parts point through the selection and optional row to the
/// individual column metrics. Rebind these slots in the same pass as
/// direct inputs, including when two readers name one stored metric.
/// The extended slot lists are private to projection, never formula IDs.
fn project(
    graph: &CellGraph,
    result: &CellResult,
    from: &Formula,
    to: &Formula,
    replay: Option<&[u32]>,
) -> Result<(CellResult, Vec<u32>)> {
    use crate::semantic_plan::values::Value;
    let Value::Table(proof) = &result.value else {
        return codec::project(result, from, to, replay);
    };
    let columns = |formula: &Formula| -> Result<_> {
        let mut slots = formula.clone();
        for index in [0, 2] {
            let Some(Input::Cell(id)) = formula.inputs.get(index) else {
                continue;
            };
            let cell = graph.get(id).ok_or_else(|| missing_result(id))?;
            match &cell.result.value {
                Value::Composition { members, .. } => {
                    slots.inputs.extend(members.iter().map(|(_, id)| Input::Cell(*id)));
                }
                // A writer or its name forwards its first input's proof.
                Value::Table(proof) if index == 0 => {
                    slots.inputs.extend(proof.parts.iter().map(|part| Input::Cell(part.1)));
                    slots.inputs.extend(proof.fixed.iter().map(|role| Input::Cell(role.metric)));
                    slots.inputs.extend(proof.premises.iter().copied().map(Input::Cell));
                    break;
                }
                _ => {}
            }
        }
        Ok(slots)
    };
    let mut source = columns(from)?;
    let mut destination = columns(to)?;
    // A chain of inverses or a role fixed by a filter can cite metrics
    // below the columns. Select their slots from the same reader graph in
    // both directions. Its traversal order, not hash order, breaks ties.
    if !proof.premises.is_empty() || !proof.fixed.is_empty() {
        let (reader, definition) = if replay.is_some() {
            (&mut destination, &mut source)
        } else {
            (&mut source, &mut destination)
        };
        let mut wanted = std::collections::BTreeSet::new();
        for id in proof.premises.iter().chain(proof.fixed.iter().map(|role| &role.metric)) {
            let cell = graph.get(id).ok_or_else(|| missing_result(id))?;
            wanted.insert(*cell.resolved.get().unwrap_or(id));
        }
        let mut pending = crate::semantic_plan::subject::cells(reader);
        let mut seen = std::collections::BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            crate::interrupt::charge(1)?;
            let cell = graph.get(&id).ok_or_else(|| missing_result(&id))?;
            let resolved = *cell.resolved.get().unwrap_or(&id);
            if wanted.contains(&resolved) {
                reader.inputs.push(Input::Cell(id));
                definition.inputs.push(Input::Cell(resolved));
            }
            pending.extend(crate::semantic_plan::subject::cells(&cell.formula));
        }
    }
    codec::project(result, &source, &destination, replay)
}

impl Store {
    pub(crate) fn save_cell(&self, formula: Formula, mut result: CellResult) -> Result<CellId> {
        let id = formula.id()?;
        result.validate_inputs(&formula)?;
        if let Some(previous) = self.cell(&id) {
            self.check_result(id, &previous, &result)?;
            return Ok(id);
        }

        let (resolved, definition, slots) = formula.resolved(&self.graph.borrow())?;
        if id == resolved {
            self.insert_definition(id, formula, result)?;
            return Ok(id);
        }

        let mut redirects = vec![];
        if let Some(definition) = definition {
            let (value, positions) =
                project(&self.graph.borrow(), &result, &slots, &definition, None)?;
            redirects = positions;
            if let Some(previous) = self.cell(&resolved) {
                self.check_result(resolved, &previous, &value)?;
            } else {
                self.insert_definition(resolved, definition, value)?;
            }
        }
        let target = self.require_cell(&resolved)?;
        result.depth = target.result.depth;
        let reader = Cell::new(formula, result);
        let _ = reader.type_hash.set(
            *target
                .type_hash
                .get()
                .ok_or_else(|| missing_result(&resolved))?,
        );
        let _ = reader.resolved.set(resolved);
        self.save_expression(id, resolved, &reader.formula, &redirects)?;
        self.graph.borrow_mut().insert(id, reader);
        Ok(id)
    }

    fn check_result(&self, id: CellId, previous: &Cell, result: &CellResult) -> Result<()> {
        let formula = &previous.formula;
        let inputs = self.input_cells(formula)?;
        if codec::body(&previous.result, formula, &inputs)?
            != codec::body(result, formula, &inputs)?
        {
            return Err(crate::CoreError::Internal(format!(
                "attempt to change immutable cell {id} ({:?})",
                formula.operation
            )));
        }
        Ok(())
    }

    fn insert_definition(
        &self,
        id: CellId,
        formula: Formula,
        mut result: CellResult,
    ) -> Result<()> {
        result.depth = depth(&self.input_cells(&formula)?)?;
        let cell = Cell::new(formula, result);
        let mut inputs = self.fetch();
        crate::semantic_plan::source::cell_source(&cell, &mut inputs)?;
        if matches!(
            cell.result.value,
            crate::semantic_plan::values::Value::Metric(_)
        ) {
            crate::invertibility::prepare(&id, &cell, &mut inputs)?;
            crate::semantic_plan::subject::prepare(&id, &cell, &mut inputs)?;
        }
        let type_hash = crate::semantic_plan::domains::Domain::signature_id(&cell, &mut inputs)?;
        let _ = cell.type_hash.set(type_hash);
        self.save_formula(id, &cell.formula)?;
        self.save_result(id, &cell)?;
        self.graph.borrow_mut().insert(id, cell);
        Ok(())
    }

    /// The two batches share the same topological decoder. The graph is
    /// published only after both passes succeed, including slot validation.
    pub(super) fn restore_graph(&self) -> Result<CellGraph> {
        read!(self, tx, {
            use crate::interrupt::{count_work, WorkKind};
            let results = tx.open_table(RESULTS).map_err(storage_error)?;
            let mut formulas = HashMap::new();
            for entry in tx
                .open_table(CELLS)
                .map_err(storage_error)?
                .iter()
                .map_err(storage_error)?
            {
                let (id, formula) = entry.map_err(storage_error)?;
                count_work(WorkKind::FormulaReads);
                formulas.insert(
                    CellId(*id.value()),
                    (codec::read_formula(formula.value())?, ()),
                );
            }
            let mut graph = CellGraph::new();
            restore(&mut graph, formulas, |graph, id, formula, ()| {
                let row = results
                    .get(&id.0)
                    .map_err(storage_error)?
                    .ok_or_else(|| missing_result(&id))?;
                count_work(WorkKind::ResultReads);
                let inputs = formula
                    .inputs
                    .iter()
                    .map(|input| match input {
                        Input::Cell(id) => graph.get(id).cloned(),
                        Input::Name(_) => None,
                    })
                    .collect::<Vec<_>>();
                let (hash, result) = codec::read_result(row.value(), &formula, &inputs)?;
                if result.depth != depth(&inputs)? {
                    return Err(storage_error(format!("invalid depth of cell {id}")));
                }
                result.validate_inputs(&formula)?;
                let cell = Cell::new(formula, result);
                let _ = cell.type_hash.set(hash);
                Ok(cell)
            })?;

            let mut readers = HashMap::new();
            for entry in tx
                .open_table(EXPRESSIONS)
                .map_err(storage_error)?
                .iter()
                .map_err(storage_error)?
            {
                let (id, bytes) = entry.map_err(storage_error)?;
                let (target, formula, redirects) =
                    read_expression(bytes.value(), |id| graph.get(id).map(|cell| &cell.formula))?;
                readers.insert(CellId(*id.value()), (formula, (target, redirects)));
            }
            restore(
                &mut graph,
                readers,
                |graph, id, formula, (target, redirects)| {
                    let (resolved, definition, slots) = formula.resolved(graph)?;
                    if resolved != target {
                        return Err(storage_error(format!(
                            "invalid selected address for reader {id}"
                        )));
                    }
                    let (hash, result) = if let Some(definition) = definition {
                        let owner = graph.get(&target).ok_or_else(|| missing_result(&target))?;
                        let hash = owner
                            .type_hash
                            .get()
                            .copied()
                            .ok_or_else(|| missing_result(&target))?;
                        let (result, _) =
                            project(graph, &owner.result, &definition, &slots, Some(&redirects))?;
                        (hash, result)
                    } else {
                        if !redirects.is_empty() {
                            return Err(storage_error("unexpected alias slot mapping"));
                        }
                        alias_result(&slots, graph)?
                    };
                    result.validate_inputs(&formula)?;
                    let cell = Cell::new(formula, result);
                    let _ = cell.resolved.set(target);
                    let _ = cell.type_hash.set(hash);
                    Ok(cell)
                },
            )?;
            Ok(graph)
        })
    }
}

/// A row removed from pending and absent from the graph is on the current
/// DFS path. The explicit stack bounds Rust stack use even for corrupt rows.
fn restore<T>(
    graph: &mut CellGraph,
    mut pending: HashMap<CellId, (Formula, T)>,
    mut decode: impl FnMut(&CellGraph, CellId, Formula, T) -> Result<Arc<Cell>>,
) -> Result<()> {
    let ids = pending.keys().copied().collect::<Vec<_>>();
    let mut open = Vec::new();
    for id in ids {
        let Some((formula, extra)) = pending.remove(&id) else {
            continue;
        };
        open.push((id, formula, extra, 0));
        while let Some((id, formula, _, next)) = open.last_mut() {
            if let Some(input) = formula.inputs.get(*next) {
                *next += 1;
                let Input::Cell(input) = input else { continue };
                if graph.contains_key(input) {
                    continue;
                }
                let input = *input;
                let (formula, extra) = pending.remove(&input).ok_or_else(|| {
                    storage_error(format!("cell {id} has a missing or cyclic input {input}"))
                })?;
                open.push((input, formula, extra, 0));
                continue;
            }
            let (id, formula, extra, _) = open.pop().expect("open cell");
            if graph.contains_key(&id) || formula.id()? != id {
                return Err(storage_error(format!(
                    "invalid or duplicate formula address {id}"
                )));
            }
            let cell = decode(graph, id, formula, extra)?;
            graph.insert(id, cell);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::{
        identity::BuiltinKind,
        values::{SetPlan, Source, StaticType, Value},
        Type,
    };
    use operation::Operation;

    fn definition(store: &Store) -> Result<CellId> {
        let dtype = Type::builtin(BuiltinKind::Number);
        store.save_cell(
            Formula {
                operation: Operation::Set(operation::SetRecipe::Structural(dtype.clone())),
                inputs: vec![],
            },
            CellResult::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: Some(Source::Nominal {
                        domain: dtype.clone(),
                    }),
                },
                StaticType::Set(dtype),
            )?,
        )
    }

    fn alias(store: &Store, name: &str, target: CellId) -> Result<CellId> {
        let key = NameKey::object("ns", name);
        store.save_cell(
            Formula {
                operation: Operation::NamedValue {
                    key: key.clone(),
                    condition: None,
                },
                inputs: vec![Input::Cell(target), Input::Name(key)],
            },
            CellResult::named_reference(target, &store.require_result(&target)?)?,
        )
    }

    fn pair(store: &Store, first: CellId, second: CellId) -> Result<CellId> {
        store.save_cell(
            Formula {
                operation: Operation::Composition(vec![]),
                inputs: vec![Input::Cell(first), Input::Cell(second)],
            },
            CellResult::new(
                Value::Composition {
                    members: vec![],
                    constraints: vec![first, second],
                },
                StaticType::Composition(vec![]),
            )?,
        )
    }

    #[test]
    fn lexical_paths_share_a_formula_and_reopen_with_their_own_slots() -> Result<()> {
        let store = Store::memory()?;
        let root = definition(&store)?;
        let first = alias(&store, "buyer", root)?;
        let second = alias(&store, "seller", root)?;
        let ids = [
            (pair(&store, first, second)?, first, second),
            (pair(&store, second, first)?, second, first),
            (pair(&store, second, second)?, second, second),
        ];
        let canonical = pair(&store, root, root)?;
        assert_eq!(store.stats().cells_created, 2);
        store.commit()?;
        store.begin()?;
        store.load_cells()?;
        for (reader, a, b) in ids {
            assert_eq!(store.resolved_id(&reader)?, canonical);
            let result = store.require_result(&reader)?;
            assert_eq!(result.depth, 1);
            let Value::Composition { constraints, .. } = result.value else {
                panic!("expected a composition")
            };
            assert_eq!(constraints, [a, b]);
            read!(store, tx, {
                for id in [reader, first, second] {
                    assert!(tx
                        .open_table(CELLS)
                        .map_err(storage_error)?
                        .get(&id.0)
                        .map_err(storage_error)?
                        .is_none());
                    assert!(tx
                        .open_table(RESULTS)
                        .map_err(storage_error)?
                        .get(&id.0)
                        .map_err(storage_error)?
                        .is_none());
                }
                Ok(())
            })?;
        }
        let target = store.require_cell(&canonical)?;
        assert_eq!(
            target.formula.inputs,
            [Input::Cell(root), Input::Cell(root)]
        );
        let slots = store.require_cell(&ids[0].0)?;
        for invalid in [&[][..], &[0, 2], &[0, 1, 1]] {
            assert!(codec::project(
                &target.result,
                &target.formula,
                &slots.formula,
                Some(invalid)
            )
            .is_err());
        }
        Ok(())
    }

    #[test]
    fn nested_key_premises_reopen_on_their_original_reader_paths() -> Result<()> {
        use crate::table_key::{KeyProof, RowKeyRule};
        let store = Store::memory()?;
        let root = definition(&store)?;
        let first = alias(&store, "buyer", root)?;
        let second = alias(&store, "seller", root)?;
        let table = |left, right| {
            let selection = pair(&store, left, right)?;
            store.save_cell(
                Formula {
                    operation: Operation::Composition(vec![]),
                    inputs: vec![Input::Cell(selection)],
                },
                CellResult::new(
                    Value::Table(Box::new(KeyProof {
                        rule: RowKeyRule::InjectiveMetric,
                        null_excludes_row: true,
                        parts: vec![],
                        fixed: vec![],
                        premises: vec![right, left],
                    })),
                    StaticType::Composition(vec![]),
                )?,
            )
        };
        let ids = [
            (table(first, second)?, [second, first]),
            (table(second, first)?, [first, second]),
        ];
        let target = table(root, root)?;
        store.commit()?;
        store.begin()?;
        store.load_cells()?;
        for (reader, expected) in ids {
            assert_eq!(store.resolved_id(&reader)?, target);
            let Value::Table(proof) = store.require_result(&reader)?.value else {
                panic!("expected table evidence")
            };
            assert_eq!(proof.premises, expected);
        }
        Ok(())
    }

    #[test]
    fn filter_domain_matches_the_definition_after_its_lexical_inputs_reopen() -> Result<()> {
        use crate::formula::{Expression, ExpressionKind, Metadata};
        use crate::semantic_plan::{
            domains::Domain,
            values::{MetricPlan, MetricType},
            Expr,
        };
        let store = Store::memory()?;
        let root = definition(&store)?;
        let dtype = Type::builtin(BuiltinKind::Number);
        let source = Source::Input(root);
        let predicate = store.save_cell(
            Formula {
                operation: Operation::Formula { unique: false },
                inputs: vec![Input::Cell(root)],
            },
            CellResult::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: source.clone(),
                    expression: Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Field {
                            plan: source,
                            name: "eligible".into(),
                        },
                    })),
                    properties: crate::metric_properties::Properties { nullable: false },
                    unique: false,
                }),
                StaticType::Metric(MetricType {
                    domain: dtype.clone(),
                    result: Type::builtin(BuiltinKind::Bool),
                }),
            )?,
        )?;
        let rows = alias(&store, "people", root)?;
        let test = alias(&store, "visible", predicate)?;
        let reader = store.save_cell(
            Formula {
                operation: Operation::Call {
                    method: operation::Method::Filter,
                    arguments: vec![operation::Argument::Input(1)],
                },
                inputs: vec![Input::Cell(rows), Input::Cell(test)],
            },
            CellResult::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: Some(Source::Filter {
                        input: Box::new(Source::Input(rows)),
                        predicate: Expr::Input(test),
                        proof: None,
                    }),
                },
                StaticType::Set(dtype),
            )?,
        )?;
        let resolved = store.resolved_id(&reader)?;
        assert_ne!(reader, resolved);
        let key = |id| {
            Domain::dimension_cell(&id, &mut store.fetch())?
                .unwrap()
                .key()
        };
        let before = key(reader)?;
        assert_eq!(before, key(resolved)?);
        store.commit()?;
        store.begin()?;
        store.load_cells()?;
        assert_eq!(before, key(reader)?);
        assert_eq!(before, key(resolved)?);
        assert_eq!(store.require_result(&resolved)?.depth, 2);
        Ok(())
    }

    #[test]
    fn corrupted_depth_cannot_replace_the_live_graph() -> Result<()> {
        let store = Store::memory()?;
        let root = definition(&store)?;
        let mut bytes = store.result_row(&root)?;
        bytes[0] = 4;
        store.write(|tx| {
            tx.open_table(RESULTS)
                .map_err(storage_error)?
                .insert(&root.0, bytes.as_slice())
                .map_err(storage_error)?;
            Ok(())
        })?;
        assert!(store
            .load_cells()
            .unwrap_err()
            .to_string()
            .contains("depth"));
        assert_eq!(store.require_result(&root)?.depth, 0);
        Ok(())
    }
}
