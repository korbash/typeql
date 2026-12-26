//! Builder recipes are the part of a module that has to survive a new
//! selection. They have their own addresses and never add lookup slots to
//! the immutable definitions shared by different readers.
use super::*;
use crate::semantic_plan::{values::StaticType, TypeId};
use operation::Operation;

pub(in crate::storage) const EXPRESSIONS: TableDefinition<&[u8; 32], &[u8]> =
    TableDefinition::new("modules.expressions");

fn input<'a>(graph: &'a CellGraph, id: &CellId) -> Result<&'a Arc<Cell>> {
    graph
        .get(id)
        .ok_or_else(|| crate::CoreError::Storage(format!("unresolved builder input {id}")))
}

impl Operation {
    /// The exact-population key and the stored definition must abstract over
    /// precisely the same lookup details.
    pub(crate) fn selected_operation(&self, arity: usize) -> Self {
        let mut operation = self.clone();
        if let Some(condition) = operation.condition() {
            return Operation::Error(condition.message());
        }
        match &mut operation {
            Operation::Member(member) | Operation::PiecewiseMember(member) => {
                // Tuple roles and system key projections select parts of a
                // value. An ordinary spelling only selected a definition.
                if arity >= 2
                    && !member.projection
                    && !matches!(
                        member.name.as_deref(),
                        Some("@key" | "@key[1]" | "@key.whole")
                    )
                {
                    member.name = None;
                    member.path = None;
                }
                member.scope = None;
            }
            Operation::Interface(interface) => {
                interface.scope = operation::AccessScope {
                    key: NameKey::QualifiedScope,
                    qualified: true,
                };
                interface.paths.clear();
                interface.name = None;
            }
            Operation::FamilyHistory(contract) => contract.clear_bindings(),
            _ => {}
        }
        operation
    }
}

impl operation::Member {
    pub(crate) fn direct_application(&self) -> bool {
        !self.projection
            && self.condition.is_none()
            && (self.path.as_ref().is_some_and(Vec::is_empty)
                || (self.path.is_none() && self.name.is_none() && self.scope.is_none()))
    }
}

impl Formula {
    // A valid key is the identity of the exact population. A failed
    // receiver temporarily supplies its own address pending reselection.
    fn uses_receiver_address(&self) -> bool {
        matches!(&self.operation, Operation::SourceField { key, .. }
            if self.inputs.first() == Some(&Input::Cell(key.domain)))
    }

    /// Return the selected address, its definition (absent for a transparent
    /// alias), and the corresponding slots in the reader's coordinate system.
    /// The two slot arrays stay aligned even when several different lookups
    /// resolve to a single input. Repeated operands remain repeated.
    pub(super) fn resolved(&self, graph: &CellGraph) -> Result<(CellId, Option<Formula>, Formula)> {
        let mut slots = Vec::new();
        let mut inputs = Vec::new();
        for item in &self.inputs {
            let Input::Cell(id) = item else { continue };
            let cell = input(graph, id)?;
            if self.operation.is_lookup() && matches!(cell.formula.operation, Operation::Scope(_)) {
                continue;
            }
            slots.push(Input::Cell(*id));
            inputs.push(Input::Cell(*cell.resolved.get().unwrap_or(id)));
        }
        let mut operation = self.operation.selected_operation(inputs.len());
        match &mut operation {
            Operation::SourceField { key, .. } if self.uses_receiver_address() => {
                if let Some(Input::Cell(domain)) = inputs.first() {
                    key.domain = *domain;
                }
            }
            Operation::NamedValue {
                key,
                condition: None,
            } if !matches!(key, NameKey::Project(ProjectName::Writer(_))) => {
                if let ([Input::Cell(selected)], [Input::Cell(address)]) =
                    (slots.as_slice(), inputs.as_slice())
                {
                    let value = &input(graph, selected)?.result;
                    match &value.r#type {
                        StaticType::Set(_) | StaticType::Metric(_) => {
                            return Ok((
                                *address,
                                None,
                                Formula {
                                    operation,
                                    inputs: slots,
                                },
                            ));
                        }
                        _ => {
                            let message = match &value.value {
                                crate::semantic_plan::values::Value::Error(cause) => {
                                    cause.message.clone()
                                }
                                _ => {
                                    "namespace value reference is not a dimension or metric".into()
                                }
                            };
                            operation = Operation::Error(message);
                        }
                    }
                } else {
                    operation = Operation::Error(format!("no namespace export {key}"));
                }
            }
            _ => {}
        }
        let slots = Formula {
            operation: operation.clone(),
            inputs: slots,
        };
        let definition = Formula { operation, inputs };
        Ok((definition.id()?, Some(definition), slots))
    }
}

/// Reconnect a direct alias to its original declaration. This uses exactly
/// the same value constructor as initial name resolution, without looking up
/// any mutable key or inferring the selected definition again.
pub(super) fn alias_result(formula: &Formula, graph: &CellGraph) -> Result<(TypeId, CellResult)> {
    let mut ids = formula.inputs.iter().filter_map(|item| match item {
        Input::Cell(id) => Some(id),
        Input::Name(_) => None,
    });
    let (Some(id), None) = (ids.next(), ids.next()) else {
        return Err(crate::CoreError::Storage(
            "alias must have one definition".into(),
        ));
    };
    let selected = input(graph, id)?;
    let hash = selected
        .type_hash
        .get()
        .copied()
        .ok_or_else(|| missing_result(id))?;
    let mut result = CellResult::named_reference(*id, &selected.result)?;
    result.depth = selected.result.depth;
    Ok((hash, result))
}

/// Ordinary derived nodes borrow their operation from the resolved formula.
/// A lookup or a provisional declaration preserves its original parameters.
pub(super) fn expression(
    resolved: CellId,
    formula: &Formula,
    redirects: &[u32],
) -> Result<Vec<u8>> {
    // The positions of fields bound by a name are a part of the reader.
    // Store them only for decoders that have such subscriptions.
    let family_aliases = matches!(formula.operation, Operation::FamilyHistory(_))
        && formula
            .inputs
            .iter()
            .any(|slot| matches!(slot, Input::Name(_)));
    let operation =
        (formula.operation.is_lookup() || formula.uses_receiver_address() || family_aliases)
            .then_some(&formula.operation);
    encode(&(resolved, operation, &formula.inputs, redirects))
}

pub(super) fn read_expression<'a>(
    bytes: &[u8],
    lookup: impl FnOnce(&CellId) -> Option<&'a Formula>,
) -> Result<(CellId, Formula, Vec<u32>)> {
    let (resolved, operation, inputs, redirects): (
        CellId,
        Option<Operation>,
        Vec<Input>,
        Vec<u32>,
    ) = decode(bytes)?;
    let target = lookup(&resolved).ok_or_else(|| missing_result(&resolved))?;
    let formula = Formula {
        operation: operation.unwrap_or_else(|| target.operation.clone()),
        inputs,
    };
    Ok((resolved, formula, redirects))
}

impl Store {
    /// Temporary overlays use the original address until publication.
    pub(crate) fn definition_id(&self, id: CellId) -> CellId {
        self.cell(&id)
            .and_then(|cell| cell.resolved.get().copied())
            .unwrap_or(id)
    }

    pub(crate) fn resolved_id(&self, id: &CellId) -> Result<CellId> {
        Ok(*self.require_cell(id)?.resolved.get().unwrap_or(id))
    }

    pub(super) fn save_expression(
        &self,
        id: CellId,
        resolved: CellId,
        formula: &Formula,
        redirects: &[u32],
    ) -> Result<()> {
        if id == resolved {
            return Ok(());
        }
        let data = expression(resolved, formula, redirects)?;
        self.write(|tx| {
            tx.open_table(EXPRESSIONS)
                .map_err(storage_error)?
                .insert(&id.0, data.as_slice())
                .map_err(storage_error)?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })?;
        self.cell_register_inputs(&id, formula)?;
        // A direct alias already holds a normal edge to its definition.
        if !formula.inputs.contains(&Input::Cell(resolved)) {
            self.cell_add_user(&Input::Cell(resolved), &User::Resolution(id))?;
        }
        self.writer()?.cell_garbage.borrow_mut().insert(id);
        Ok(())
    }

    pub(super) fn remove_expression(
        &self,
        id: CellId,
        resolved: CellId,
        formula: &Formula,
    ) -> Result<()> {
        if !formula.inputs.contains(&Input::Cell(resolved)) {
            self.cell_remove_user(&Input::Cell(resolved), &User::Resolution(id))?;
        }
        self.write(|tx| {
            tx.open_table(EXPRESSIONS)
                .map_err(storage_error)?
                .remove(&id.0)
                .map_err(storage_error)?;
            tx.open_table(users::REFCOUNT)
                .map_err(storage_error)?
                .remove(&id.0)
                .map_err(storage_error)?;
            self.row_writes.set(self.row_writes.get() + 2);
            self.changed.set(true);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::{
        identity::BuiltinKind,
        values::{SetPlan, Source, Value},
        Type,
    };

    fn add(graph: &mut CellGraph, formula: Formula, result: CellResult) -> Result<CellId> {
        let id = formula.id()?;
        let cell = Cell::new(formula, result);
        let _ = cell.type_hash.set(cell.result.type_id());
        graph.insert(id, cell);
        Ok(id)
    }

    fn lookup(
        path: &str,
        spelling: &str,
        receiver: CellId,
        selected: CellId,
        scope: CellId,
    ) -> Formula {
        let key = NameKey::FileScope(path.to_owned());
        Formula {
            operation: Operation::Member(operation::Member {
                name: Some(spelling.into()),
                scope: Some(operation::AccessScope {
                    key: key.clone(),
                    qualified: false,
                }),
                path: Some(vec![]),
                ..Default::default()
            }),
            inputs: vec![
                Input::Cell(receiver),
                Input::Cell(selected),
                Input::Cell(scope),
                Input::Name(key),
                Input::Name(NameKey::MetricFamily {
                    namespace: "shop".into(),
                    name: "amount".into(),
                }),
            ],
        }
    }

    #[test]
    fn scoped_readers_share_only_the_selected_definition() -> Result<()> {
        let mut graph = CellGraph::new();
        let mut leaf = |operation| {
            add(
                &mut graph,
                Formula {
                    operation,
                    inputs: vec![],
                },
                test_result(1.into()),
            )
        };
        let scope = leaf(Operation::Scope(Default::default()))?;
        let receiver = leaf(Operation::Unit)?;
        let selected = leaf(Operation::Literal(operation::Datum::Integer(1)))?;
        let changed = leaf(Operation::Literal(operation::Datum::Integer(2)))?;
        let a = lookup("prices.lua", "amount", receiver, selected, scope);
        let b = lookup("report.lua", "renamed", receiver, selected, scope);
        let c = lookup("report.lua", "renamed", receiver, changed, scope);
        assert_ne!(a.id()?, b.id()?);
        let expected = Formula::application(receiver, selected);
        for read in [&a, &b] {
            let (id, definition, slots) = read.resolved(&graph)?;
            assert_eq!(id, expected.id()?);
            assert_eq!(definition.as_ref(), Some(&expected));
            assert_eq!(slots.inputs, expected.inputs);
        }
        assert_ne!(c.resolved(&graph)?.0, expected.id()?);
        Ok(())
    }

    #[test]
    fn aliases_preserve_operand_slots_without_adding_definitions() -> Result<()> {
        let mut graph = CellGraph::new();
        let dtype = Type::builtin(BuiltinKind::Number);
        let number = add(
            &mut graph,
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
        )?;
        let mut readers = vec![];
        for name in ["A", "B"] {
            let key = NameKey::object("sales", name);
            let formula = Formula {
                operation: Operation::NamedValue {
                    key: key.clone(),
                    condition: None,
                },
                inputs: vec![Input::Cell(number), Input::Name(key)],
            };
            let (id, definition, _) = formula.resolved(&graph)?;
            assert_eq!(id, number);
            assert!(definition.is_none());
            let (hash, result) = alias_result(&formula, &graph)?;
            assert_eq!(hash, graph[&number].result.type_id());
            assert_eq!(result.depth, graph[&number].result.depth);
            let reader = add(&mut graph, formula, result)?;
            graph[&reader].resolved.set(id).unwrap();
            readers.push(Input::Cell(reader));
        }
        assert_ne!(readers[0], readers[1]);
        let operation = Operation::OneOf;
        let expression = Formula {
            operation,
            inputs: readers.clone(),
        };
        let (_, definition, slots) = expression.resolved(&graph)?;
        assert_eq!(slots.inputs, readers);
        assert_eq!(definition.unwrap().inputs, vec![Input::Cell(number); 2]);
        Ok(())
    }

    #[test]
    fn a_family_alias_changes_only_the_reader_and_roundtrips_its_subscription() -> Result<()> {
        use crate::history::{recipe, Contract, Field, FieldSource};
        let mut graph = CellGraph::new();
        let number = Type::builtin(BuiltinKind::Number);
        let mut header = |name: &str| {
            add(
                &mut graph,
                recipe(
                    Operation::Family {
                        name: name.into(),
                        key: number.clone(),
                        revision: number.clone(),
                    },
                    [],
                ),
                test_result(1.into()),
            )
        };
        let own = header("shop.Deal")?;
        let person = header("shop.Person")?;
        let other = header("shop.Other")?;
        let contract = Contract::new(vec![1])?;
        let empty = recipe(Operation::FamilyHistory(Box::new(contract.clone())), [own]);
        let build = |target, alias| {
            contract.clone().extend(
                &empty,
                Field {
                    name: "buyer".into(),
                    source: FieldSource::Json("buyer_id".into()),
                    dtype: number.clone(),
                    versions: vec![1],
                    target: None,
                },
                Some(target),
                alias,
            )
        };
        let key = NameKey::object("people", "Contact");
        let direct = build(person, None)?;
        let alias = build(person, Some((key.clone(), false)))?;
        let different = build(other, Some((key.clone(), false)))?;
        let (id, definition, slots) = alias.resolved(&graph)?;
        let definition = definition.unwrap();
        assert_ne!(direct.id()?, alias.id()?);
        assert_eq!(id, direct.id()?);
        assert_eq!(definition, direct);
        assert_eq!(slots, direct);
        assert_ne!(different.resolved(&graph)?.0, id);
        let Operation::FamilyHistory(selected) = &definition.operation else {
            unreachable!()
        };
        assert!(selected.aliases(&definition)?.is_empty());
        let data = expression(id, &alias, &[])?;
        let (_, reader, _) = read_expression(&data, |input| (*input == id).then_some(&definition))?;
        assert_eq!(reader, alias);
        let Operation::FamilyHistory(original) = &reader.operation else {
            unreachable!()
        };
        assert_eq!(
            original.aliases(&reader)?,
            BTreeMap::from([(0, (key, false))])
        );
        Ok(())
    }

    #[test]
    fn discarding_one_reader_releases_only_its_subscriptions() -> Result<()> {
        let store = Store::memory()?;
        let definition = Formula {
            operation: Operation::fixture("checked".into(), operation::Datum::Null),
            inputs: vec![],
        };
        let result = test_result(1.into());
        let target = store.save_cell(definition.clone(), result.clone())?;
        let mut readers = vec![];
        for label in ["shop", "finance"] {
            let missing = NameKey::object(label, "discount");
            let formula = Formula {
                operation: definition.operation.clone(),
                inputs: vec![Input::Name(missing.clone())],
            };
            let id = formula.id()?;
            let reader = Cell::new(formula.clone(), result.clone());
            reader.resolved.set(target).unwrap();
            store.save_expression(id, target, &formula, &[])?;
            store.graph.borrow_mut().insert(id, reader);
            store.cell_bind(
                "out",
                label,
                &Name {
                    cell: id,
                    source: None,
                    metadata: NameMetadata::fixture(label, None, None),
                },
            )?;
            let (address, restored, redirects) = read!(store, tx, {
                let table = tx.open_table(EXPRESSIONS).map_err(storage_error)?;
                let row = table.get(&id.0).map_err(storage_error)?.unwrap();
                read_expression(row.value(), |key| (*key == target).then_some(&definition))
            })?;
            assert_eq!(address, target);
            assert_eq!(restored, formula);
            assert!(redirects.is_empty());
            assert_eq!(store.name_users(&missing)?, vec![User::Cell(id)]);
            let name = store.cell_name("out", label)?.unwrap();
            let bytes = codec::candidate(&name, store.resolved_id(&name.cell)?)?;
            let (owner, published) = codec::read_candidate(&bytes)?;
            assert_eq!(owner.cell, id);
            assert_eq!(owner.metadata.owner(), label);
            assert_eq!(published, target);
            readers.push((missing, id));
        }
        assert_eq!(store.cell_refcount(&target)?, 2);
        let publication = |label: &str| User::Name {
            key: NameKey::object("out", label),
            declared_by: label.to_owned(),
        };
        assert_eq!(
            store.definition_users(&target)?,
            vec![publication("finance"), publication("shop")]
        );
        store.cell_unbind("out", "shop")?;
        store.cell_collect_garbage()?;
        assert!(store.name_users(&readers[0].0)?.is_empty());
        assert_eq!(
            store.name_users(&readers[1].0)?,
            vec![User::Cell(readers[1].1)]
        );
        assert_eq!(store.cell_refcount(&target)?, 1);
        assert_eq!(
            store.definition_users(&target)?,
            vec![publication("finance")]
        );
        assert_eq!(store.resolved_id(&readers[1].1)?, target);
        store.cell_unbind("out", "finance")?;
        store.cell_collect_garbage()?;
        assert!(store.name_users(&readers[1].0)?.is_empty());
        assert!(store.cell(&target).is_none());
        Ok(())
    }
}
