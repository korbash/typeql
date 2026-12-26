//! Published tables and storage requirements (reverse-sources.md): typed physical
//! contracts, separately from logical cells.
use super::automatic::{automatic_key, PreparedGroups};
use super::derivation::Identifying;
use super::*;
use crate::lua_boundary::{DimensionInput, DisplayScope, ExpressionSite, TableDeclaration};
use crate::refresh::Fill;
use crate::storage::{
    bindings::{history as history_binding, *},
    CellInput, CellNameKey, DiagnosticSubject, ProjectName,
};

pub(super) fn binding_key(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::canonical::key(value)?)
    ))
}

/// The binding key of the table object `(namespace, name)`: an object key
/// admits one publication, so `from` addresses it before it is published.
pub(super) fn table_key(namespace: &str, name: &str) -> Result<String> {
    binding_key(&("table", namespace, name))
}

/// The same owner subscription and selected cell are recorded on publication
/// and when a wave changes the checked writer's fact root.
pub(super) fn arrival_claim(
    binding: &str,
    writer: CellId,
    domain: CellId,
    fact: CellId,
    select: impl FnOnce(&CellNameKey) -> Result<Vec<crate::semantic_plan::evaluation::NameBinding>>,
) -> Result<CellFormula> {
    let owner = CellNameKey::Project(ProjectName::ArrivalOwner(fact));
    let selected = select(&owner)?;
    let mut inputs = vec![
        CellInput::Cell(writer),
        CellInput::Cell(domain),
        CellInput::Name(owner),
    ];
    inputs.extend(selected.into_iter().map(|name| CellInput::Cell(name.cell)));
    Ok(CellFormula {
        operation: Operation::ImplementationWriter(binding.to_owned()),
        inputs,
    })
}

/// A root with an empty local key needs no physical identifying columns.
/// Subscribe even when the current key is nonempty or not yet available.
/// Reselect after both domain substitution and a change to the key itself.
pub(super) fn select_representation_key(
    inputs: &mut Vec<CellInput>,
    mut names: impl crate::semantic_plan::evaluation::ReadNames,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<()> {
    inputs.truncate(row_key::representation_inputs(inputs).0.len());
    let Some(CellInput::Cell(domain)) = inputs.get(1) else {
        return Err(CoreError::Internal("missing table domain".into()));
    };
    let owner = *domain;
    let domain = fetch.cell(domain)?;
    let crate::semantic_plan::values::StaticType::Set(dtype) = &domain.result.r#type else {
        return Ok(());
    };
    if let Some([root]) = dtype.nominal_roots().as_deref() {
        let marker = CellNameKey::base_key(root)?;
        let selected = names.bindings(&marker)?;
        inputs.push(CellInput::Name(marker));
        if let [key] = selected.as_slice() {
            inputs.push(CellInput::Cell(key.cell));
        } else if crate::history::key_family(root).is_some() {
            // Current and key images have no public field for the stable
            // component. Keep their key alive through the representation,
            // including Unit for which no column can provide that edge.
            if let Some(history) = crate::history::reference_domain(owner, fetch)? {
                let base = crate::history::unfiltered(history.cell, fetch)?;
                inputs.push(CellInput::Cell(complete(crate::history::field(base, "id"))?));
            }
        }
    }
    Ok(())
}

/// The author binds only the key of an input table. Add the slots of the
/// input format, and rebuild them when a branch of the history changes.
pub(super) fn select_input_slots(
    storage: &Storage,
    inputs: &mut [CellInput],
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<()> {
    if !storage.direct_input() {
        return Ok(());
    }
    let [CellInput::Cell(selection), CellInput::Cell(domain), _, CellInput::Cell(slots), ..] =
        inputs
    else {
        return Err(CoreError::Internal("missing table slots".into()));
    };
    // An unresolved history is reported by the representation itself.
    let Some(history) = crate::history::domain(*domain, fetch)?
        .filter(|history| history.kind == crate::history::Kind::History)
    else {
        return Ok(());
    };
    let formats = Graph::input_slots(&history)?;
    let mut rebuild = |composition: &mut CellId,
                       cell: &dyn Fn(&str, CellId) -> Result<CellId>|
     -> Result<()> {
        let formula = fetch.cell(composition)?.formula.clone();
        let Operation::Composition(names) = formula.operation else {
            return Err(CoreError::Internal("table slots are not a composition".into()));
        };
        let mut members = names
            .into_iter()
            .zip(formula.inputs)
            .filter(|(name, _)| !crate::storage::bindings::history::input_slot(name))
            .collect::<Vec<_>>();
        for (name, metric) in &formats {
            members.push((name.clone(), CellInput::Cell(cell(name, *metric)?)));
        }
        let (names, inputs) = members.into_iter().unzip();
        *composition = complete(CellFormula {
            operation: Operation::Composition(names),
            inputs,
        })?;
        Ok(())
    };
    rebuild(selection, &|_, metric| Ok(metric))?;
    rebuild(slots, &|name, _| {
        complete(CellFormula {
            operation: Operation::RowColumn(name.into()),
            inputs: vec![CellInput::Cell(*domain)],
        })
    })
}

/// A full binding `t[expression] = formula` is labelled by its equation, so
/// the same equation twice is one statement. The label names the slot in both
/// compositions of the table; it follows the cells of the equation.
fn label_row_slots(names: &mut Vec<String>, formulas: &mut Vec<CellId>, expressions: &mut Vec<CellId>) {
    let mut kept = 0;
    for index in 0..names.len() {
        let label = if names[index].starts_with(ROW_SLOT) {
            let label = row_slot_label(&expressions[index], &formulas[index]);
            if names[..kept].contains(&label) {
                continue;
            }
            label
        } else {
            std::mem::take(&mut names[index])
        };
        names[kept] = label;
        formulas[kept] = formulas[index];
        expressions[kept] = expressions[index];
        kept += 1;
    }
    for list in [formulas, expressions] {
        list.truncate(kept);
    }
    names.truncate(kept);
}

/// A replaced cell of an equation changes the label of its slot: a warm
/// table has the labels of a cold build of the same equations.
pub(super) fn select_row_slots(
    inputs: &mut [CellInput],
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<()> {
    let [CellInput::Cell(selection), _, _, CellInput::Cell(slots), ..] = inputs else {
        return Ok(());
    };
    let read = |cell: &CellId, fetch: &mut dyn crate::storage::ReadCells| -> Result<Option<(Vec<String>, Vec<CellId>)>> {
        let formula = fetch.cell(cell)?.formula.clone();
        let Operation::Composition(names) = formula.operation else { return Ok(None) };
        let cells = formula
            .inputs
            .iter()
            .filter_map(|input| match input {
                CellInput::Cell(cell) => Some(fetch.current(cell)),
                CellInput::Name(_) => None,
            })
            .collect::<Vec<_>>();
        Ok((cells.len() == names.len()).then_some((names, cells)))
    };
    // A failed composition is reported by the representation itself.
    let (Some((mut names, mut formulas)), Some((slot_names, mut expressions))) =
        (read(selection, fetch)?, read(slots, fetch)?)
    else {
        return Ok(());
    };
    if names != slot_names || !names.iter().any(|name| name.starts_with(ROW_SLOT)) {
        return Ok(());
    }
    label_row_slots(&mut names, &mut formulas, &mut expressions);
    if names == slot_names {
        return Ok(());
    }
    for (composition, cells) in [(selection, formulas), (slots, expressions)] {
        *composition = complete(CellFormula {
            operation: Operation::Composition(names.clone()),
            inputs: cells.into_iter().map(CellInput::Cell).collect(),
        })?;
    }
    Ok(())
}

/// Readers find the slots of a table through the Names of its inputs.
pub(super) fn name_input_slots(store: &crate::storage::Store, table: &CellId) -> Result<()> {
    let cell = store.require_cell(table)?;
    let Operation::ImplementationRepresentation { binding, .. } = &cell.formula.operation else {
        return Err(CoreError::Internal("expected an input table".into()));
    };
    for (slot, input) in [("selection", 0), ("slots", 3)] {
        let CellInput::Cell(current) = &cell.formula.inputs[input] else {
            return Err(CoreError::Internal("missing table slots".into()));
        };
        let key = BindingCell::named(binding, slot).0;
        // A table that lost its publication has no Name to move.
        if let Some(name) = store.cell_get_name(&key)?.filter(|name| name.cell != *current) {
            store.cell_put_name(&key, &CellName { cell: *current, ..name })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod singleton;

/// A `from` entry that is not a published table.
const NOT_A_TABLE: &str =
    "from принимает только опубликованные таблицы; опубликуйте таблицу присваиванием в namespace";

impl Graph {
    pub(super) fn physical_selection(
        &self,
        domain: &CellId,
        scope: &DisplayScope,
    ) -> Result<(CellId, crate::scope::FileScope)> {
        let (selected, context) = self.lookup_decision_for(None, scope, None, domain, true)?;
        // A name with several best candidates (the bases of a union each
        // declare their own `id`) is a metric of no single domain covering
        // the target: `view_columns` leaves it out. The selection itself is
        // kept, so a change of the view reaches the recovery by Name.
        Ok((complete(selected.formula)?, context))
    }
    fn physical_publish(
        &self,
        key: &str,
        root: CellId,
        origin: NameOwner,
        definition: Option<crate::lua_boundary::DeclarationLocation>,
    ) -> Result<()> {
        crate::context::with(|c| {
            c.store.cell_check_export(
                &CellNameKey::Project(ProjectName::Binding(key.into())),
                None,
            )?;
            c.store.publish_physical_binding(key, root, origin, definition)
        })
    }

    /// `row.COL` of a table storing `domain`, of the declared type `dtype`;
    /// in an optional table every column may be NULL (an absent row), so
    /// its type is the declared one or Null (semantics §5.3).
    pub(super) fn row_column(
        &self,
        domain: CellId,
        declared_type: CellId,
        name: &str,
        optional: bool,
    ) -> Result<CellId> {
        let dtype = declared_type;
        let dtype = match optional {
            false => dtype,
            true => {
                let declared = crate::context::with(|c| c.store.require_result(&dtype))?;
                let crate::semantic_plan::values::StaticType::Set(declared) = declared.r#type
                else {
                    return Err("t:row: тип колонки должен быть типом TypeQL".into());
                };
                let nullable = declared.union(&crate::semantic_plan::Type::builtin(
                    crate::semantic_plan::identity::BuiltinKind::Null,
                ))?;
                super::cell_build::type_cell_for(&nullable, &mut complete)?
            }
        };
        complete(CellFormula {
            operation: Operation::RowColumn(name.into()),
            // In an optional table the declared type stays as the third input:
            // the join column of the identity is checked against it.
            inputs: match optional {
                false => vec![CellInput::Cell(domain), CellInput::Cell(dtype)],
                true => vec![
                    CellInput::Cell(domain),
                    CellInput::Cell(dtype),
                    CellInput::Cell(declared_type),
                ],
            },
        })
    }

    /// `ns.NAME = t` (reverse-sources.md «Таблица»): the table object with
    /// all of its columns. Any failed column rejects the whole declaration.
    /// Publish the table cell even when an input currently has an error.
    /// A later declaration in the same wave can repair the input without
    /// re-executing the module that created the table.
    pub(super) fn publish_table(
        &mut self,
        namespace: &str,
        name: &str,
        table: TableDeclaration,
        location: &DeclarationLocation,
    ) -> Result<CellId> {
        let mut address = None;
        self.publish_addressed_table(namespace, name, table, location, &mut address)
            .map_err(|error| match address {
                Some((storage, fill)) => storage.located(&fill, error),
                None => error,
            })
    }

    /// `address` is set once the storage options are read: later errors of
    /// this declaration name the physical table.
    fn publish_addressed_table(
        &mut self,
        namespace: &str,
        name: &str,
        table: TableDeclaration,
        location: &DeclarationLocation,
        address: &mut Option<(Storage, Fill)>,
    ) -> Result<CellId> {
        if let Some(previous) = &table.published {
            return Err(format!(
                "таблица уже опубликована как {previous}; локальную таблицу публикуют один раз"
            )
            .into());
        }
        let catalog = table.catalog.is_some();
        let mut optional = false;
        let mut max_lag = None;
        let mut fill = Fill::Unmanaged;
        let storage = match (&table.storage, &table.catalog) {
            (Some(storage), None) => {
                let binding = declaration_syntax::table_binding(self, storage)?;
                max_lag = binding.max_lag;
                optional = binding.optional;
                fill = binding.fill;
                Storage::Table(TableStorage {
                    database: binding.database,
                    table: binding.table,
                    key: binding.key,
                    json: binding.json,
                })
            }
            (None, Some(options)) => Storage::Finite {
                rows: declaration_syntax::catalog_rows(options, |scalar| {
                    let dtype = scalar
                        .dtype
                        .as_ref()
                        .filter(|_| !scalar.unit && scalar.duration_unit.is_none())
                        .ok_or("catalog values must be scalar literals")?;
                    let cell = self.syntax_cell(dtype.clone())?;
                    let value =
                        crate::context::with(|context| context.store.require_result(&cell))?;
                    let crate::semantic_plan::values::StaticType::Set(dtype) = value.r#type
                    else {
                        return Err("catalog literal requires a scalar type".into());
                    };
                    self.with_builtin_types(|builtins| {
                        crate::membership::typed_literal(&dtype, &scalar.datum(), builtins)
                            .map(|(_, value)| value)
                    })
                })?,
            },
            _ => return Err(CoreError::Internal("table has no storage".into())),
        };
        let message = if catalog {
            "catalog requires a dimension schema"
        } else {
            "materialized_as expects a dimension"
        };
        *address = Some((storage.clone(), fill.clone()));
        let domain = self.syntax_cell(table.domain.ok_or(message)?)?;
        if !fill.unmanaged() {
            if optional {
                return Err("changes and refresh do not support optional tables".into());
            }
            // On an input table the list orders its branches. A function
            // that filters rows is refused with the other conditions of
            // this history: none of them is one of its branches.
            if !table.row_inverse.is_empty() && !matches!(fill, Fill::Changes(_)) {
                return Err("refresh does not support t:with_inverse".into());
            }
            for column in &table.columns {
                let Some(name) = column.name.as_deref() else {
                    // Intake may also read an existing input key as a direct
                    // reference (semantics §5.3.1). The resolved equation is
                    // checked at publication; any other row expression is
                    // refused there. A refresh writes every column it binds.
                    if matches!(fill, Fill::Changes(_)) {
                        continue;
                    }
                    return Err("refresh does not support full bindings t[expression]".into());
                };
                if column.unused {
                    return Err(format!("managed column {name} cannot be tq.unused").into());
                }
                if storage.direct_input()
                    && (crate::storage::bindings::history::input_slot(name) || name == typeql_protocol::refresh::PARAMS_COLUMN) {
                    return Err(format!("H:changes binds only the key columns, {name} belongs to the input format").into());
                }
                if name == "updated_at" || (matches!(fill, Fill::Changes(_))
                    && matches!(name, "_batch_id" | "_updated_at" | "_tq_problem" | "_tq_label")) {
                    return Err(format!("reserved managed column {name}").into());
                }
            }
        }
        let domain_ready = self.error_message(&domain)?.is_none();
        if domain_ready {
            self.require_binding_dimension(&domain, message)?;
        }
        // Every binding is an equation `expression over the row = formula`
        // (semantics §5.3), one slot of the table: the short form `t.NAME = f`
        // is the slot labelled NAME whose expression is `row.NAME` (typed by
        // `t:row`, or by the formula when undeclared); the full form
        // `t[expression] = f` is labelled by its equation. The physical types
        // of `t:row` are the `row.COL` cells of this table.
        let mut row_names = Vec::new();
        let mut row_cells = Vec::new();
        for column in table.row.iter().flatten() {
            let dtype = self.syntax_cell(
                column
                    .dimension
                    .dimension()
                    .cloned()
                    .ok_or("t:row: тип колонки должен быть типом TypeQL")?,
            )?;
            row_cells.push(self.row_column(domain, dtype, &column.name, optional)?);
            row_names.push(column.name.clone());
        }
        let mut names = Vec::new();
        let mut cells = Vec::new();
        let mut expressions = Vec::new();
        let mut unused = Vec::new();
        let mut columns_at = Vec::new();
        for column in &table.columns {
            if column.unused {
                unused.extend(column.name.clone());
                continue;
            }
            let cell =
                self.scalar_argument(column.value.as_ref().ok_or("table column has no formula")?)?;
            let (label, expression) = match (&column.name, &column.expression) {
                (Some(name), _) => {
                    let expression = match row_names.iter().position(|declared| declared == name) {
                        Some(index) => row_cells[index],
                        None => complete(CellFormula {
                            operation: Operation::RowColumn(name.clone()),
                            inputs: vec![CellInput::Cell(domain)],
                        })?,
                    };
                    (name.clone(), expression)
                }
                // Labelled by its equation below (`label_row_slots`).
                (None, Some(expression)) => (ROW_SLOT.to_owned(), self.scalar_argument(expression)?),
                (None, None) => {
                    return Err(CoreError::Internal("table binding has no column".into()))
                }
            };
            names.push(label.clone());
            cells.push(cell);
            expressions.push(expression);
            if column.name.is_some() {
                columns_at.push((label, cell, column.location.clone()));
            }
        }
        label_row_slots(&mut names, &mut cells, &mut expressions);
        if let Some(column) = storage
            .explicit_key()
            .into_iter()
            .flatten()
            .find(|column| unused.contains(column))
        {
            return Err(format!(
                "колонка {column} помечена tq.unused и не может быть ключом строки"
            )
            .into());
        }
        let selection = complete(CellFormula {
            operation: Operation::Composition(names.clone()),
            inputs: cells.iter().copied().map(CellInput::Cell).collect(),
        })?;
        let row = complete(CellFormula {
            operation: Operation::Composition(row_names),
            inputs: row_cells.into_iter().map(CellInput::Cell).collect(),
        })?;
        let slots = complete(CellFormula {
            operation: Operation::Composition(names.clone()),
            inputs: expressions.into_iter().map(CellInput::Cell).collect(),
        })?;
        let origin = crate::context::with(|c| c.store.name_owner(Some(location)))?;
        let key = table_key(namespace, name)?;
        let row_inverse = table
            .row_inverse
            .iter()
            .map(|argument| self.scalar_argument(argument))
            .collect::<Result<Vec<_>>>()?;
        let mut inputs = vec![
            CellInput::Cell(selection),
            CellInput::Cell(domain),
            CellInput::Cell(row),
            CellInput::Cell(slots),
        ];
        inputs.extend(row_inverse.iter().copied().map(CellInput::Cell));
        let store = &crate::context::current().store;
        select_input_slots(&storage, &mut inputs, &mut store.fetch())?;
        select_representation_key(&mut inputs, store.names(), &mut store.fetch())?;
        let [CellInput::Cell(selection), _, _, CellInput::Cell(slots), ..] = inputs[..] else {
            return Err(CoreError::Internal("missing table slots".into()));
        };
        let (_, scope) = self.file_scope_value_for(&table.scope, Some(&location.path))?;
        let mut root = complete(CellFormula {
            operation: Operation::ImplementationRepresentation {
                binding: key.clone(),
                storage: storage.clone(),
                scope,
                name: format!("{namespace}.{name}"),
                unused,
                optional,
                max_lag,
                fill: fill.clone(),
            },
            inputs,
        })?;
        if !fill.unmanaged() {
            let (database, table) = storage.table().ok_or("only a physical table can be managed")?;
            let address = constraints::scan(database, table);
            if matches!(&fill, Fill::Changes(changes) if constraints::scan(&changes.input.database, &changes.input.table) == address) {
                return Err("changes.input must be separate from the managed state table".into());
            }
            let candidate = CellNameKey::Project(ProjectName::WriterCandidate {
                address: address.clone(),
                publication: format!("{namespace}.{name}"),
            });
            crate::context::current().store.cell_put_name(&candidate, &CellName {
                source: None,
                cell: root,
                metadata: NameMetadata::new(origin.clone(), NameProvenance::ImplementationInput),
            })?;
            let writer = self.named_input(CellNameKey::Project(ProjectName::Writer(address)))?;
            root = complete(CellFormula {
                operation: Operation::ImplementationWriter(key.clone()),
                inputs: vec![CellInput::Cell(root), CellInput::Cell(domain), CellInput::Cell(writer)],
            })?;
            // Only a checked physical writer can claim an arrival history.
            // Recompute the root after a name substitution, just as for
            // the exact domain of a metric declaration.
            if matches!(fill, Fill::Changes(_)) {
                let session = crate::context::current();
                let store = &session.store;
                let fact = fact::owner_key(root, &mut store.fetch())?;
                let candidate = CellNameKey::Project(ProjectName::ArrivalCandidate {
                    root: fact,
                    publication: format!("{namespace}.{name}"),
                });
                store.cell_put_name(&candidate, &CellName {
                    source: None,
                    cell: root,
                    metadata: NameMetadata::new(origin.clone(), NameProvenance::ImplementationInput),
                })?;
                root = complete(arrival_claim(&key, root, domain, fact, |owner| {
                    store.cell_selector_bindings(owner)
                })?)?;
            }
        }
        // A failed table is still published, so warm and cold builds agree and
        // a repair upstream reaches it. Its own error is reported at the
        // publication; one inherited from a column at that column only.
        // The representation cell is the contract; these names address its
        // inputs for readers (`Representation::of`).
        crate::context::with(|c| {
            for (slot, cell) in [("domain", domain), ("selection", selection), ("row", row), ("slots", slots)] {
                c.store.physical_input(&key, slot, cell, origin.clone())?;
            }
            for (index, cell) in row_inverse.iter().enumerate() {
                c.store
                    .physical_input(&key, &format!("row_inverse:{index}"), *cell, origin.clone())?;
            }
            Ok::<_, CoreError>(())
        })?;
        for (column, cell, at) in columns_at {
            let Some(at) = at else { continue };
            crate::context::with(|c| {
                c.store.cell_put_name(
                    &BindingCell::named(&key, &format!("column:{column}")).0,
                    &CellName {
                        source: None,
                        cell,
                        metadata: NameMetadata::new(
                            origin.clone(),
                            NameProvenance::TableColumn(at),
                        ),
                    },
                )
            })?;
        }
        self.physical_publish(&key, root, origin, Some(location.clone()))?;
        Ok(root)
    }

    /// `D:require_storage { from = tables, max_lag = limit }`: every promised property of `D` must be
    /// recoverable from the selected tables (semantics §5.4). The tables are
    /// read through their object Names, so the declaration does not depend
    /// on which modules have executed: the contract is derived after the
    /// wave, when every published table is known (`publish_recoveries`).
    pub(super) fn require_storage(
        &mut self,
        site: &ExpressionSite,
        target: DimensionInput,
        target_scope: &DisplayScope,
        tables: Option<Vec<Option<DimensionInput>>>,
        max_lag: Option<u64>,
    ) -> Result<()> {
        let target_reference = self.returned_reference(target.clone())?;
        let target = self.syntax_cell(target)?;
        if self.error_message(&target)?.is_none() {
            self.require_binding_dimension(&target, "require_storage target must be a dimension")?;
        }
        let explicit = tables.is_some();
        if tables.as_ref().is_some_and(Vec::is_empty) {
            return Err("from ожидает непустой список опубликованных таблиц".into());
        }
        let store = &crate::context::current().store;
        let mut objects = Vec::new();
        let mut bindings = BTreeMap::new();
        let tables = tables.unwrap_or_default();
        for table in &tables {
            let key = match table.clone().ok_or(NOT_A_TABLE)? {
                DimensionInput::Name {
                    key: key @ CellNameKey::Object { .. },
                } => key,
                other => {
                    let cell = self.syntax_cell(other)?;
                    if self.error_message(&cell)?.is_some() {
                        // A shared failure does not imply equal requirements.
                        // Include the complete set of sources, even those
                        // following the first failure, by name or cell.
                        let mut sources = BTreeSet::new();
                        let mut failure = cell;
                        for source in &tables {
                            let source = source.clone().ok_or(NOT_A_TABLE)?;
                            sources.insert(self.returned_reference(source.clone())?);
                            // Select a stable cause for the unordered set.
                            if let DimensionInput::Name {
                                key: CellNameKey::Object { .. },
                            } = &source
                            {
                                continue;
                            }
                            let candidate = self.syntax_cell(source)?;
                            if candidate < failure && self.error_message(&candidate)?.is_some() {
                                failure = candidate;
                            }
                        }
                        let (_, view) = self.file_scope_value_for(target_scope, None)?;
                        let origin = store.name_owner(site.location.as_ref())?;
                        let key = binding_key(&(
                            "failed_recovery",
                            &origin.declared_by,
                            &target_reference,
                            &view,
                            max_lag,
                            &sources,
                        ))?;
                        return self.declare_failed_recovery(site, target, failure, origin, key);
                    }
                    return Err(NOT_A_TABLE.into());
                }
            };
            let (namespace, name) = key.member().expect("an object key");
            let namespace = namespace.to_string();
            bindings.insert(format!("{namespace}.{name}"), table_key(&namespace, name)?);
            if !objects.contains(&key) {
                objects.push(key);
            }
        }
        let (visible, target_view) = self.physical_selection(&target, target_scope)?;
        let origin = crate::context::with(|c| c.store.name_owner(site.location.as_ref()))?;
        let key = binding_key(&(
            "require_storage",
            explicit,
            max_lag,
            &origin.declared_by,
            &target_reference,
            &target_view,
            &bindings,
        ))?;
        // Derived in `publish_recoveries` once the tables are known.
        let slots = vec![
            (BindingCell::named(&key, "target"), target),
            (BindingCell::named(&key, "target_selection"), visible),
            (BindingCell::named(&key, "visible"), visible),
        ];
        let declaration = Recovery {
            role: RecoveryRole::Required { explicit, max_lag },
            target: slots[0].0.clone(),
            target_selection: slots[1].0.clone(),
            target_view,
            identity: String::new(),
            fact_value: vec![],
            reads: vec![],
            sources: bindings,
            tables: objects,
            lookups: vec![],
            parts: vec![],
            discriminator: None,
            stored: vec![],
        };
        let name = declaration.name(&key);
        // Equal requirements in one module have the same proof.
        if store.cell_get_name(&name)?.is_some() {
            return Ok(());
        }
        let metadata = NameMetadata::new(
            origin.clone(),
            NameProvenance::RecoveryDeclaration(site.location.clone()),
        );
        // The stored predecessor, even while its module re-executes and is
        // about to declare it again: an unchanged request keeps its derived
        // contract and creates no cells.
        if let Some(root) = store.cell_stored_name(&name)? {
            let previous = store.recovery_recipe(&root.cell)?;
            let same = (!explicit || previous.tables == declaration.tables)
                && previous.target_view == declaration.target_view
                && store
                    .cell_stored_name(&previous.target.0)?
                    .is_some_and(|slot| slot.cell == target)
                && store
                    .cell_stored_name(&BindingCell::named(&key, "visible").0)?
                    .is_some_and(|slot| slot.cell == visible);
            if same {
                for slot in recovery_slots(&previous, &key) {
                    if let Some(stored) = store.cell_stored_name(&slot.0)? {
                        store.cell_put_name(&slot.0, &stored)?;
                    }
                }
                store.cell_put_name(
                    &name,
                    &CellName {
                        source: None,
                        cell: root.cell,
                        metadata,
                    },
                )?;
                let diagnostic = CellNameKey::Diagnostic {
                    module: origin.declared_by.clone(),
                    name: format!("require_storage:{key}"),
                };
                let binding = CellNameKey::Project(ProjectName::Binding(key.clone()));
                // Reclaim this unchanged publication, or its rejection, from
                // the retiring module.
                for reclaimed in [binding, diagnostic] {
                    if let Some(candidate) = store.cell_stored_name(&reclaimed)? {
                        store.cell_put_name(&reclaimed, &candidate)?;
                    }
                }
                return Ok(());
            }
        }
        let (operation, inputs) = recovery_formula(store, &key, declaration, slots, &origin)?;
        let cell = complete(CellFormula { operation, inputs })?;
        store.cell_put_name(
            &name,
            &CellName {
                source: None,
                cell,
                metadata,
            },
        )?;
        self.affected_recoveries.insert(name);
        Ok(())
    }

    /// The recovery contract of `target` from the selected tables and its
    /// implementation slots (architecture §3.10 `recoveries`). `visible` is
    /// the selection of the target view; it follows namespace changes.
    fn recovery_contract(
        &self,
        key: &str,
        target: CellId,
        visible: CellId,
        recovery: &Recovery,
        bindings: BTreeMap<String, String>,
        prepared: &mut PreparedGroups,
    ) -> Result<(Recovery, Vec<(BindingCell, CellId)>)> {
        let store = &crate::context::current().store;
        let role = recovery.role;
        // A named bundle may borrow the exact automatic group's structural
        // proof. An unrestricted requirement must still try other groups.
        let mut automatic = None;
        let proof = match role {
            RecoveryRole::Automatic => {
                automatic = prepared.remove(key);
                automatic.as_ref().filter(|_| recovery.sources == bindings)
            }
            RecoveryRole::Required { explicit: true, .. } if !prepared.is_empty() => {
                let domain = store
                    .cell_dimension_domain(&target)?
                    .ok_or("expected a dimension")?;
                prepared.get(&automatic_key(domain.key()?, &bindings)?)
            }
            _ => None,
        }
        .filter(|proof| proof.target == target);
        // A qualified view can select the same fields as an unqualified
        // publication. Compare the actual named cells, never just types.
        let shared_view = match proof {
            Some(proof) if !proof.subset => {
                proof.visible == visible
                    || view_columns(store, &proof.visible)? == view_columns(store, &visible)?
            }
            _ => false,
        };
        let properties = match proof {
            Some(proof) if shared_view => std::rc::Rc::clone(&proof.properties),
            _ => std::rc::Rc::new(recovery_properties(store, &target, &visible, &bindings)?),
        };
        let proof = proof.filter(|proof| shared_view || proof.properties == properties);
        let promised = &properties.promised;
        let fact_value = &properties.fact_value;
        let check = |group: &mut super::derivation::Derived| {
            if recovery.is_automatic() {
                return Ok(Lookups::default());
            }
            self.checked_group(
                group,
                key,
                "",
                None,
                Lookups {
                    max_lag: role.max_lag(),
                    ..Default::default()
                },
            )
        };
        let derived = match proof {
            Some(_) if recovery.is_automatic() => automatic.map(|proof| proof.derived),
            Some(proof) if proof.covers_requirement() => Some(proof.derived.clone()),
            _ => None,
        };
        let (derived, lookups) = match derived {
            Some(mut group) => {
                let lookups = check(&mut group)?;
                (group, lookups)
            }
            None => self.derive_recovery(
                &target,
                promised,
                &properties.identifying,
                &bindings,
                role,
                check,
            )?,
        };
        let bindings = selected_bindings(bindings, &derived);
        // A fact value is identified by its projections, not by a field.
        let identity = match fact_value.is_empty() {
            true => derived.identity.first().cloned().unwrap_or_default(),
            false => String::new(),
        };
        // Every promised property recovered by at least one read.
        let held = promised
            .iter()
            .filter(|(name, _)| derived.provides(name))
            .collect::<Vec<_>>();
        let selection = complete(CellFormula {
            operation: Operation::Composition(held.iter().map(|(name, _)| name.clone()).collect()),
            inputs: held
                .iter()
                .map(|(_, cell)| CellInput::Cell(*cell))
                .collect(),
        })?;
        let mut slots = vec![
            (BindingCell::named(key, "target"), target),
            (BindingCell::named(key, "target_selection"), selection),
            (BindingCell::named(key, "visible"), visible),
        ];
        let parts = recovery_parts(&derived.parts, &mut slots, |name| BindingCell::named(key, name));
        // Requirements prove the promised fields and their inverse lookups.
        // Only a query provider needs the index of other stored expressions.
        let mut stored = Vec::new();
        let mut by_formula = BTreeMap::new();
        let mut promised_keys = BTreeSet::new();
        if recovery.is_automatic() {
            stored = stored_formulas(store, &bindings, &derived.reads)?;
            let mut fetch = store.fetch();
            for (name, cell) in promised {
                let crate::semantic_plan::values::Value::Metric(_) =
                    crate::storage::ReadCells::read(&mut fetch, cell)?.1.value
                else {
                    continue;
                };
                let formula = crate::semantic_plan::values::stored_key(*cell, &mut fetch)?;
                // An identity computed on the whole union can itself be
                // the stored inverse. Its formula must stay readable even
                // when none of the individual roots has a table.
                if *name == identity
                    && matches!(store.require_cell(&store.physical_declared_metric(cell)?)?.formula.operation,
                        Operation::Formula { unique: true })
                {
                    continue;
                }
                promised_keys.insert(formula);
                if *name == identity {
                    continue;
                }
                if let crate::semantic_plan::subject::Term::Leaf(leaf) =
                    crate::semantic_plan::subject::term(cell, &mut fetch)?
                {
                    if matches!(
                        store.formula(&leaf)?.map(|formula| formula.operation),
                        Some(Operation::SourceField { .. })
                    ) {
                        continue;
                    }
                }
                by_formula.insert(name.clone(), formula);
            }
        }
        let mut reads = Vec::new();
        for (index, read) in derived.reads.into_iter().enumerate() {
            let slot = |name: &str| BindingCell::named(key, &format!("read:{index}:{name}"));
            slots.push((slot("population"), read.population));
            // The recipes of this read, in view order.
            let mut fields = Vec::new();
            for (name, mut field, implementation) in field_slots(read.fields) {
                let cell = slot(&name);
                field.cell = Some(cell.clone());
                slots.push((cell.clone(), implementation));
                if let Some(formula) = by_formula.get(&field.field) {
                    stored.push(StoredFormula {
                        formula: *formula,
                        table: read.source.clone(),
                        slot: field.field.clone(),
                        kind: read.kind,
                        subject: field.subject.clone(),
                        read: Some(index),
                        cell: Some(cell),
                        rule: field.rule.clone(),
                        field: Some(field.field.clone()),
                    });
                }
                fields.push(field);
            }
            // The computed formulas this read supplies (semantics §5.4.2,
            // item 3): a table of the whole set or an optional one.
            if recovery.is_automatic() && matches!(read.kind, ReadKind::Whole | ReadKind::Optional)
            {
                // A reference key can be outside the inverse image or the
                // referenced subset (§5.4.1, rule 4). Reading it directly
                // would bypass both that test and the lookup's lag limit.
                let keys = fields
                    .iter()
                    .filter(|field| field.rule == "reference")
                    .flat_map(|field| field.columns.iter().cloned())
                    .collect::<BTreeSet<_>>();
                for found in self.derive_stored(&read.binding)? {
                    let direct = !found.decoded;
                    if promised_keys.contains(&found.formula)
                        || (direct && keys.contains(&found.slot))
                    {
                        continue;
                    }
                    let cell = if direct {
                        slot(&format!("stored:{}", found.slot))
                    } else {
                        // A decoded slot can participate in several inverse
                        // paths, including different decoded parents.
                        slot(&format!("decoded:{}:{}:{}", found.formula, found.implementation, found.slot))
                    };
                    slots.push((cell.clone(), found.implementation));
                    let known = stored.iter_mut().find(|entry| {
                        entry.read.is_none()
                            && entry.formula == found.formula
                            && entry.table == read.source
                            && entry.slot == found.slot
                    });
                    match known {
                        Some(entry) => {
                            entry.read = Some(index);
                            entry.cell = Some(cell);
                            entry.rule = found.rule;
                        }
                        None => stored.push(StoredFormula {
                            formula: found.formula,
                            table: read.source.clone(),
                            slot: found.slot,
                            kind: read.kind,
                            subject: render_formula(store, &found.formula)?,
                            read: Some(index),
                            cell: Some(cell),
                            rule: found.rule,
                            field: None,
                        }),
                    }
                }
            }
            reads.push(RecoveryRead {
                source: read.source,
                binding: read.binding,
                kind: read.kind,
                population: slot("population"),
                fields,
            });
        }
        stored.sort_by(|a, b| (a.formula, &a.table, &a.slot).cmp(&(b.formula, &b.table, &b.slot)));
        slots.extend(lookups.slots);
        let lookups = lookups
            .found
            .into_iter()
            .map(|(_, lookup)| lookup)
            .collect::<Vec<_>>();
        let declaration = Recovery {
            role,
            target: slots[0].0.clone(),
            target_selection: slots[1].0.clone(),
            target_view: recovery.target_view.clone(),
            identity,
            fact_value: fact_value.clone(),
            reads,
            sources: bindings,
            tables: vec![],
            lookups,
            parts,
            discriminator: derived.discriminator,
            stored,
        };
        Ok((declaration, slots))
    }

    /// A structurally complete group proves a requirement only if each
    /// promised field has a usable recipe, including all inverse keys.
    /// Trials share catalog subscriptions, but only the winning trial's
    /// implementation slots and lookup declarations are published.
    fn checked_group(
        &self,
        group: &mut super::derivation::Derived,
        key: &str,
        prefix: &str,
        subject: Option<&str>,
        mut lookups: Lookups,
    ) -> Result<Lookups> {
        let mut missing = BTreeMap::<String, Vec<String>>::new();
        let mut memo = BTreeMap::new();
        for read in &mut group.reads {
            let mut usable = Vec::new();
            let mut distinct = BTreeSet::new();
            for (mut field, implementation) in std::mem::take(&mut read.fields) {
                match lookups.trial(|proof| {
                    self.lookups_of(key, prefix, subject.unwrap_or(&field.subject), implementation, proof)
                }) {
                    Ok(()) => {
                        let cell = specialize(implementation, &lookups.selected, &mut memo)?;
                        if !distinct.insert((field.field.clone(), cell)) {
                            continue;
                        }
                        if implementation != cell {
                            selected_evidence(&mut field, cell, &group.parts)?;
                        }
                        usable.push((field, cell));
                    }
                    Err(CoreError::UnavailableReference(cause)) => {
                        let errors = missing.entry(field.field).or_default();
                        if !errors.contains(&cause) {
                            errors.push(cause);
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
            read.fields = usable;
        }
        for read in &group.reads {
            for (field, _) in &read.fields {
                missing.remove(&field.field);
            }
        }
        if !missing.is_empty() {
            return Err(CoreError::UnavailableReference(
                missing
                    .into_values()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        Ok(lookups)
    }

    /// Rule 4: the inverse keys an implementation reads, each recovered
    /// through a physical implementation of its set.
    fn lookups_of(
        &self,
        key: &str,
        prefix: &str,
        subject: &str,
        implementation: CellId,
        lookups: &mut Lookups,
    ) -> Result<()> {
        let store = &crate::context::current().store;
        let dependencies = store.recipe_dependencies(&implementation)?;
        let mut errors = Vec::new();
        let prove = |function, exact, proof: &mut Lookups| -> Result<()> {
            if proof.found.iter().any(|(known, _)| *known == function) {
                return Ok(());
            }
            let slot = format!("{prefix}lookup:{}", proof.found.len());
            let lookup = self.key_lookup(key, &slot, subject, function, exact, proof)?
                .map_err(CoreError::UnavailableReference)?;
            proof.found.push((function, lookup));
            Ok(())
        };
        for &function in &dependencies.keys {
            let inputs = store.inverse_inputs(function)?;
            if inputs.as_slice() != [function] {
                // A failed attempt at a whole-domain key cannot lend any
                // bindings, freshness evidence or choices to its branches.
                match lookups.trial(|proof| prove(function, true, proof)) {
                    Ok(()) => continue,
                    Err(CoreError::UnavailableReference(_)) => {}
                    Err(error) => return Err(error),
                }
            }
            for input in inputs {
                match prove(input, false, lookups) {
                    Ok(()) => {}
                    Err(CoreError::UnavailableReference(error)) => {
                        if !errors.contains(&error) {
                            errors.push(error);
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        if !errors.is_empty() {
            return Err(CoreError::UnavailableReference(errors.join("\n")));
        }
        for &choice in &dependencies.choices {
            if !lookups.selected.contains_key(&choice) {
                lookups.prove_one(choice, store.recipe_alternatives(&choice)?, |proof, candidate| {
                    self.lookups_of(key, prefix, subject, candidate, proof)
                })?;
            }
        }
        Ok(())
    }

    /// Rule 4 (semantics §5.4.1): the inverse key `function` is recovered
    /// through a physical implementation of the referenced set (reverse-sources.md
    /// «Восстановление»): the found fact's identity and the key, read from
    /// the tables of that implementation. Keys recovered through further references
    /// follow their own sets; a key needed again on its own chain is a cycle.
    fn key_lookup(
        &self,
        key: &str,
        slot: &str,
        subject: &str,
        function: CellId,
        exact: bool,
        outer: &mut Lookups,
    ) -> Result<std::result::Result<KeyLookup, String>> {
        let store = &crate::context::current().store;
        let mut fetch = store.fetch();
        let value = store.require_result(&function)?;
        let (domain, metric) = store.inverse_input_domain(&function)?;
        let set = match &value.r#type {
            crate::semantic_plan::values::StaticType::Metric(dtype) => {
                dtype.domain.presentation()?
            }
            crate::semantic_plan::values::StaticType::Set(dtype) => dtype.presentation()?,
            _ => return Err("inverse lookup requires a metric".into()),
        };
        let name = super::derivation::metric_name(store, &metric)?;
        let field = match store.formula(&metric)?.map(|formula| formula.operation) {
            Some(Operation::SourceField { key, .. }) => {
                crate::semantic_plan::identity::metric_label(&key.name).to_owned()
            }
            _ => "key".into(),
        };
        // Only automatic declarations are providers. A requirement with a
        // narrow view, a fixed bundle or a freshness limit proves no more
        // than its own statement and never enters this search.
        let request = LookupRequest {
            key,
            slot,
            subject,
            metric,
            name: &name,
            field: &field,
            set: &set,
            version: None,
        };
        let mut candidates = Vec::new();
        for (declaration, entry) in self.catalog_recoveries(&domain)? {
            if store.cell_declaration_retiring(entry.metadata.owner(), &declaration) {
                continue;
            }
            let recovery = store.recovery_recipe(&entry.cell)?;
            if let Some((other, candidate)) = recovery.reference_target(store, &domain)? {
                // Coverage was proved by reference_target. Prefer exact
                // populations when the reverse inclusion holds too.
                let wider = !domain.covers(&candidate)?;
                if !(exact && wider) {
                    candidates.push((wider, declaration, recovery, other));
                }
            }
        }
        candidates.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let mut cause = None;
        for (_, declaration, recovery, other) in candidates {
            let CellNameKey::Project(ProjectName::Recovery { binding, .. }) = &declaration else {
                continue;
            };
            let result =
                self.lookup_candidate(&request, binding, &declaration, &recovery, other, outer);
            match result {
                Ok(Ok(found)) => return Ok(Ok(found)),
                Err(error) if error.invalidates_command() => return Err(error),
                Ok(Err(message)) => {
                    cause.get_or_insert(message);
                }
                Err(error) => {
                    cause.get_or_insert_with(|| format!("{subject}: {error}"));
                }
            }
        }
        // A computed image/current needs no physical copy of its own.
        // Prove enumeration on the exact input of that computation. A
        // table listing live IDs cannot witness membership in the image.
        if let Some(history) = history_binding::lookup(metric, &mut fetch)? {
            let request = LookupRequest {
                metric: history.state_key,
                version: history.version,
                ..request
            };
            for (declaration, entry) in self.catalog_recoveries(&history.population)? {
                if store.cell_declaration_retiring(entry.metadata.owner(), &declaration) {
                    continue;
                }
                let CellNameKey::Project(ProjectName::Recovery { binding, .. }) = &declaration
                else {
                    continue;
                };
                let recovery = store.recovery_recipe(&entry.cell)?;
                let Some((other, candidate)) =
                    recovery.reference_target(store, &history.population)?
                else {
                    continue;
                };
                if !history.population.covers(&candidate)? {
                    continue;
                }
                match self.lookup_candidate(
                    &request,
                    binding,
                    &declaration,
                    &recovery,
                    other,
                    outer,
                ) {
                    Ok(Ok(mut found)) => {
                        found.key = metric;
                        return Ok(Ok(found));
                    }
                    Err(error) if error.invalidates_command() => return Err(error),
                    Ok(Err(message)) => {
                        cause.get_or_insert(message);
                    }
                    Err(error) => {
                        cause.get_or_insert_with(|| format!("{subject}: {error}"));
                    }
                }
            }
        }
        let mut cause =
            cause.unwrap_or_else(|| format!("{subject}: у {set} нет физической реализации"));
        if let Some(limit) = outer.max_lag {
            cause.push_str(&format!(" (max_lag = {limit} с)"));
        }
        Ok(Err(cause))
    }

    fn lookup_candidate(
        &self,
        request: &LookupRequest<'_>,
        binding: &str,
        declaration: &CellNameKey,
        recovery: &Recovery,
        other: CellId,
        outer: &mut Lookups,
    ) -> Result<std::result::Result<KeyLookup, String>> {
        let store = &crate::context::current().store;
        let mut fetch = store.fetch();
        let LookupRequest {
            key,
            slot,
            subject,
            metric,
            name,
            field,
            set,
            version,
        } = *request;
        let missing = format!("{subject}: физическая реализация {set} не восстанавливает {name}");
        if let Some(start) = outer
            .chain
            .iter()
            .position(|(known, cell, _)| known == binding && *cell == metric)
        {
            let mut links = outer.chain[start..]
                .iter()
                .map(|(_, _, name)| name.clone())
                .collect::<Vec<_>>();
            links.push(name.to_owned());
            return Ok(Err(format!(
                "{subject}: цикл по ключам: {}",
                links.join(" → ")
            )));
        }
        let tables = match self.table_bindings(&recovery.tables) {
            Ok(Ok(tables)) => tables,
            Err(error) if error.invalidates_command() => return Err(error),
            Ok(Err(_)) | Err(_) => return Ok(Err(missing)),
        };
        let Some(visible) = store.cell_get_name(&BindingCell::named(binding, "visible").0)? else {
            return Ok(Err(missing));
        };
        let role = RecoveryRole::Required {
            explicit: false,
            max_lag: outer.max_lag,
        };
        let tables = self.eligible_tables(tables, role)?;
        let RecoveryProperties {
            promised,
            identifying,
            local_key,
            ..
        } = recovery_properties(store, &other, &visible.cell, &tables)?;
        let candidates = match identifying {
            Identifying::OneOf(names)
            | Identifying::Available {
                candidates: names, ..
            } => names,
            Identifying::All(_) => return Ok(Err(missing)),
        };
        // Require only the lookup key and some usable identity. Other
        // candidate identities are alternatives, not extra obligations.
        let mut fields = Vec::new();
        let mut hidden = BTreeSet::new();
        for candidate in &candidates {
            let Some((_, cell)) = promised.iter().find(|(known, _)| known == candidate) else {
                return Ok(Err(missing));
            };
            let cell = match crate::semantic_plan::subject::term(cell, &mut fetch)? {
                crate::semantic_plan::subject::Term::Leaf(leaf) => leaf,
                _ => *cell,
            };
            if cell != metric && Some(cell) != local_key {
                hidden.insert(candidate.clone());
            }
            fields.push((candidate.clone(), cell));
        }
        if !matches!(store.require_result(&metric)?.r#type, crate::semantic_plan::values::StaticType::Set(_))
            && !fields.iter().any(|(_, cell)| *cell == metric) {
            let field = if fields.iter().any(|(known, _)| known == field) {
                format!("(lookup:{metric})")
            } else {
                field.to_owned()
            };
            fields.push((field, metric));
        }
        if let Some(version) = version {
            fields.push(("(history:version)".into(), version));
        }
        let identifying = Identifying::Available { candidates, hidden };
        let (derived, nested) =
            match self.derive_recovery(&other, &fields, &identifying, &tables, role, |group| {
                let mut chain = outer.chain.clone();
                chain.push((binding.to_owned(), metric, name.to_owned()));
                self.checked_group(
                    group,
                    key,
                    &format!("{slot}:"),
                    Some(subject),
                    Lookups {
                        max_lag: outer.max_lag,
                        chain,
                        ..Default::default()
                    },
                )
            }) {
                Ok(proof) => proof,
                Err(error) if error.invalidates_command() => return Err(error),
                Err(CoreError::UnavailableReference(cause)) => return Ok(Err(cause)),
                Err(_) => return Ok(Err(missing)),
            };
        let tables = selected_bindings(tables, &derived);
        fields.retain(|(field, _)| derived.provides(field));
        let Some(identity) = derived.identity.first().cloned() else {
            return Ok(Err(missing));
        };
        // The key may be stored by several tables of the set: every read
        // that recovers it is an implementation.
        let parts = derived.parts;
        let discriminator = derived.discriminator;
        let slot_name = |name: &str| BindingCell::named(key, &format!("{slot}:{name}"));
        let target_selection = complete(CellFormula {
            operation: Operation::Composition(
                fields.iter().map(|(name, _)| name.clone()).collect(),
            ),
            inputs: fields
                .iter()
                .map(|(_, cell)| CellInput::Cell(*cell))
                .collect(),
        })?;
        let mut slots = vec![
            (slot_name("target"), other),
            (slot_name("target_selection"), target_selection),
        ];
        let parts = recovery_parts(&parts, &mut slots, slot_name);
        let mut reads = Vec::new();
        for (index, read) in derived.reads.into_iter().enumerate() {
            let population = slot_name(&format!("read:{index}:population"));
            slots.push((population.clone(), read.population));
            let mut derivations = Vec::new();
            for (name, mut derivation, implementation) in field_slots(read.fields) {
                let field_slot = slot_name(&format!("read:{index}:{name}"));
                derivation.cell = Some(field_slot.clone());
                slots.push((field_slot, implementation));
                derivations.push(derivation);
            }
            reads.push(RecoveryRead {
                source: read.source,
                binding: read.binding,
                kind: read.kind,
                population,
                fields: derivations,
            });
        }
        slots.extend(nested.slots);
        outer.slots.extend(slots);
        Ok(Ok(KeyLookup {
            key: metric,
            table: set.to_owned(),
            recovery: Recovery {
                role: RecoveryRole::Automatic,
                target: slot_name("target"),
                target_selection: slot_name("target_selection"),
                target_view: Default::default(),
                identity,
                fact_value: vec![],
                reads,
                parts,
                discriminator,
                sources: tables,
                tables: recovery.tables.clone(),
                lookups: nested.found.into_iter().map(|(_, lookup)| lookup).collect(),
                stored: vec![],
            },
            declaration: Some(declaration.clone()),
        }))
    }

    /// The named tables of a bundle, as they are published now: binding
    /// keys by `namespace.name`, or the failed table.
    fn table_bindings(
        &self,
        tables: &[CellNameKey],
    ) -> Result<std::result::Result<BTreeMap<String, String>, CellId>> {
        let store = &crate::context::current().store;
        let mut bindings = BTreeMap::new();
        for object in tables {
            let (namespace, table) = object.member().expect("an object key");
            let label = format!("{namespace}.{table}");
            let Some(bound) = store.cell_get_name(object)? else {
                return Err(format!("таблица {label} не опубликована").into());
            };
            if self.error_message(&bound.cell)?.is_some() {
                return Ok(Err(bound.cell));
            }
            match store.formula(&bound.cell)?.map(|formula| formula.operation) {
                Some(Operation::ImplementationRepresentation { binding, .. }
                    | Operation::ImplementationWriter(binding))
                    if binding == table_key(&namespace.to_string(), table)? =>
                {
                    bindings.insert(label, binding);
                }
                Some(Operation::ImplementationRepresentation { .. } | Operation::ImplementationWriter(_)) => {
                    return Err(
                        format!("{label}: from выбирает таблицу по имени её публикации").into(),
                    )
                }
                _ => return Err(NOT_A_TABLE.into()),
            }
        }
        Ok(Ok(bindings))
    }

    /// A named proof must use its entire bundle. An unrestricted proof
    /// can discard stale alternatives before solving for coverage.
    fn eligible_tables(
        &self,
        tables: BTreeMap<String, String>,
        role: RecoveryRole,
    ) -> Result<BTreeMap<String, String>> {
        let store = &crate::context::current().store;
        let mut eligible = BTreeMap::new();
        for (name, binding) in tables {
            if let Some(limit) = role.max_lag() {
                let Some(Contract::Representation(table)) =
                    store.physical_binding(&binding)?.map(|b| b.contract)
                else {
                    return Err(NOT_A_TABLE.into());
                };
                if !table.meets_lag(Some(limit)) {
                    if role.explicit() {
                        return Err(format!(
                            "require_storage: {name} не удовлетворяет max_lag = {limit} с"
                        )
                        .into());
                    }
                    continue;
                }
            }
            eligible.insert(name, binding);
        }
        if eligible.is_empty() {
            let limit = role
                .max_lag()
                .map_or_else(String::new, |n| format!(" при max_lag = {n} с"));
            return Err(
                format!("require_storage: нет подходящих опубликованных таблиц{limit}").into(),
            );
        }
        Ok(eligible)
    }

    /// Tables are read through Names, so a changed table reaches its
    /// recoveries without re-executing Lua: the contract is derived again
    /// from the current tables (architecture §3.10).
    fn refresh_recovery(
        &self,
        name: &CellNameKey,
        mut root: CellName,
        recovery: Recovery,
        prepared: &mut PreparedGroups,
    ) -> Result<Refresh> {
        let CellNameKey::Project(ProjectName::Recovery { binding: key, .. }) = name else {
            return Ok(Refresh::Ready(root, recovery));
        };
        let store = &crate::context::current().store;
        let Some(visible) = store.cell_get_name(&BindingCell::named(key, "visible").0)? else {
            return Ok(Refresh::Ready(root, recovery));
        };
        let target = recovery.target.cell(store)?;
        self.require_binding_dimension(&target, "require_storage target must be a dimension")?;
        // Even a fixed bundle and a failed proof must follow a new,
        // moved or withdrawn key from a namespace outside the view.
        if let Some(domain) = store.cell_dimension_domain(&target)? {
            for root in domain.nominal_roots().unwrap_or_default() {
                self.catalog_dependencies
                    .borrow_mut()
                    .insert(CellNameKey::base_key(&root)?);
            }
        }
        let tables = match recovery.role {
            RecoveryRole::Required {
                explicit: false, ..
            } => self.catalog_tables(&target)?,
            _ => recovery.tables.clone(),
        };
        let bindings = match self.table_bindings(&tables)? {
            Ok(bindings) => bindings,
            Err(failed) => return Ok(Refresh::Failed(target, failed)),
        };
        let bindings = self.eligible_tables(bindings, recovery.role)?;
        let (mut declaration, slots) =
            self.recovery_contract(key, target, visible.cell, &recovery, bindings, prepared)?;
        declaration.tables = tables;
        let mut unchanged = declaration == recovery;
        for (slot, cell) in &slots {
            unchanged &= store
                .cell_get_name(&slot.0)?
                .is_some_and(|current| current.cell == *cell);
        }
        if unchanged {
            return Ok(Refresh::Ready(root, recovery));
        }
        let origin = root.metadata.owner_origin();
        // An unchanged requirement can reclaim its previous slots before the
        // tables are refreshed. Retire only recipes the new contract lost,
        // including slots of nested lookups, in the same name draft.
        if declaration != recovery {
            let retained = slots
                .iter()
                .map(|(slot, _)| &slot.0)
                .collect::<BTreeSet<_>>();
            for slot in recovery_slots(&recovery, key) {
                if !retained.contains(&slot.0)
                    && store
                        .cell_get_name(&slot.0)?
                        .is_some_and(|current| current.metadata.owner_origin() == origin)
                {
                    store.cell_delete_name(&slot.0)?;
                }
            }
        }
        let (operation, inputs) =
            recovery_formula(store, key, declaration.clone(), slots, &origin)?;
        root.cell = complete(CellFormula { operation, inputs })?;
        store.cell_put_name(name, &root)?;
        Ok(Refresh::Ready(root, declaration))
    }

    /// Report the failed source at the storage requirement. The diagnostic
    /// belongs to this check and never participates in SQL source selection.
    fn declare_failed_recovery(
        &mut self,
        site: &ExpressionSite,
        target: CellId,
        failure: CellId,
        origin: NameOwner,
        key: String,
    ) -> Result<()> {
        let cause = self
            .error_message(&failure)?
            .ok_or("failed from source has no error")?;
        let name = CellNameKey::Project(ProjectName::Binding(key));
        // Equal failed requirements in one module share a single cause,
        // just as equal successful requirements share a proof.
        if crate::context::with(|c| c.store.cell_get_name(&name))?.is_some() {
            return Ok(());
        }
        let cell = complete(CellFormula {
            operation: Operation::Error(cause),
            inputs: vec![CellInput::Cell(target), CellInput::Cell(failure)],
        })?;
        crate::context::with(|c| {
            let metadata = NameMetadata::new(
                origin,
                NameProvenance::PhysicalBinding {
                    kind: crate::storage::bindings::BindingKind::Requirement,
                    definition: site.location.clone(),
                },
            );
            c.store.cell_put_name(
                &name,
                &CellName {
                    source: None,
                    cell,
                    metadata,
                },
            )
        })
    }

    fn require_binding_dimension(&self, cell: &CellId, message: &str) -> Result<()> {
        let result = crate::context::with(|c| c.store.require_result(cell))?;
        if let crate::semantic_plan::values::Value::Error(error) = result.value {
            return Err(error.into());
        }
        if matches!(
            result.r#type,
            crate::semantic_plan::values::StaticType::Set(_)
        ) {
            return Ok(());
        }
        Err(message.into())
    }

    pub(crate) fn publish_recoveries(&mut self) -> Result<()> {
        let mut prepared = self.refresh_catalog()?;
        let pending = std::mem::take(&mut self.affected_recoveries);
        if pending.is_empty() {
            return Ok(());
        }
        let store = &crate::context::current().store;
        let mut declarations: BTreeMap<String, (CellNameKey, CellName, Recovery)> = BTreeMap::new();
        let mut refresh_failures = BTreeMap::new();
        let mut failed_tables = BTreeMap::new();
        let mut catalog_inputs = BTreeMap::new();
        // Catalogue declarations (targets, views and table names) already
        // exist. Borrow their proofs for checks before moving each proof
        // into its automatic record. Publication still follows validation.
        let (providers, checks): (Vec<_>, Vec<_>) = pending.into_iter().partition(|name| {
            matches!(name, CellNameKey::Project(ProjectName::Recovery { binding, .. }) if prepared.contains_key(binding))
        });
        for name in checks.into_iter().chain(providers) {
            let CellNameKey::Project(ProjectName::Recovery { binding, .. }) = &name else {
                unreachable!("only recovery declarations can be scheduled");
            };
            if declarations.contains_key(binding) {
                continue;
            }
            let Some(root) = store.cell_get_name(&name)? else {
                continue;
            };
            let recovery = store.recovery_recipe(&root.cell)?;
            let (root, recovery) =
                match self.refresh_recovery(&name, root.clone(), recovery.clone(), &mut prepared) {
                    Ok(Refresh::Ready(root, recovery)) => (root, recovery),
                    Ok(Refresh::Failed(target, failure)) => {
                        failed_tables.insert(binding.clone(), (target, failure));
                        (root, recovery)
                    }
                    Err(error) if error.invalidates_command() => return Err(error),
                    Err(error) => {
                        refresh_failures.insert(binding.clone(), error);
                        (root, recovery)
                    }
                };
            // Even a failed proof watches the relevant catalog names, so
            // publishing a missing table or inverse key repairs it in place.
            catalog_inputs.insert(binding.clone(), self.take_catalog_dependencies());
            declarations.insert(binding.clone(), (name, root, recovery));
        }

        let mut rejected = refresh_failures;
        let mut candidates = BTreeSet::new();
        for (key, (_, _, recovery)) in &declarations {
            if rejected.contains_key(key) || failed_tables.contains_key(key) {
                continue;
            }
            match store
                .physical_validate_recovery_inputs(recovery)
                .and_then(|_| store.physical_validate_columns(recovery))
            {
                Ok(()) => {
                    candidates.insert(key.clone());
                }
                Err(error) if error.invalidates_command() => return Err(error),
                Err(error) => {
                    rejected.insert(key.clone(), error);
                }
            }
        }
        // Requirements depend only on automatic implementations. Neither a
        // successful check nor a failed one changes the set of providers.
        let mut dependencies = BTreeMap::new();
        for key in &candidates {
            let recovery = &declarations[key].2;
            if recovery.is_automatic() {
                continue;
            }
            let available = |key: &str| match declarations.get(key) {
                Some((_, _, candidate)) => Ok(candidate.is_automatic() && candidates.contains(key)),
                None => store.physical_is_published(key),
            };
            match store.physical_validate_recovery(key, recovery, available) {
                Ok(check) => {
                    dependencies.insert(key.clone(), check.dependencies);
                }
                Err(error) if error.invalidates_command() => return Err(error),
                Err(error) => {
                    rejected.insert(key.clone(), error);
                }
            }
        }
        for (key, (name, mut root, recovery)) in declarations {
            let binding = CellNameKey::Project(ProjectName::Binding(key.clone()));
            let diagnostic = CellNameKey::Diagnostic {
                module: root.metadata.owner().to_owned(),
                name: format!("require_storage:{key}"),
            };
            let selected = dependencies.get(&key).into_iter().flatten();
            save_recovery_dependencies(
                store,
                &name,
                &mut root,
                &recovery,
                selected,
                catalog_inputs.remove(&key).unwrap_or_default(),
            )?;
            if recovery.is_automatic()
                && (failed_tables.contains_key(&key) || rejected.contains_key(&key))
            {
                // Publication checks the table itself. A partial set of
                // bindings need not be sufficient for a recovery.
                store.cell_delete_name(&binding)?;
                continue;
            }
            if let Some((target, failure)) = failed_tables.remove(&key) {
                // The failed table reports the cause; the target forwards it.
                store.cell_delete_name(&diagnostic)?;
                let cause = complete(CellFormula {
                    operation: Operation::Error(
                        self.error_message(&failure)?
                            .ok_or("failed table has no error")?,
                    ),
                    inputs: vec![CellInput::Cell(target), CellInput::Cell(failure)],
                })?;
                store.cell_put_name(
                    &binding,
                    &CellName {
                        source: None,
                        cell: cause,
                        metadata: NameMetadata::new(
                            root.metadata.owner_origin(),
                            NameProvenance::PhysicalBinding {
                                kind: crate::storage::bindings::BindingKind::Requirement,
                                definition: None,
                            },
                        ),
                    },
                )?;
            } else if let Some(error) = rejected.remove(&key) {
                store.cell_delete_name(&binding)?;
                reject_recovery(store, name, root.metadata, &diagnostic, error)?;
            } else {
                store.cell_delete_name(&diagnostic)?;
                // The declaration cell is the contract. A column rename keeps
                // the binding address; the wave updates the recipe and slots
                // in a new declaration cell, which the binding then selects.
                let origin = root.metadata.owner_origin();
                let current = store.physical_is_published(&key)?
                    && store.cell_get_name(&binding)?.is_some_and(|name| {
                        name.cell == root.cell && name.metadata.owner_origin() == origin
                    });
                if !current {
                    store.cell_delete_name(&binding)?;
                    self.physical_publish(&key, root.cell, origin, None)?;
                }
            }
        }
        Ok(())
    }
}

/// A read may have several implementations of one property. Address
/// these by the implementation cell so their order never redirects a
/// binding. Keep the existing address for a single recipe.
fn field_slots(
    fields: Vec<(FieldDerivation, CellId)>,
) -> impl Iterator<Item = (String, FieldDerivation, CellId)> {
    let mut names = BTreeSet::new();
    let mut repeated = BTreeSet::new();
    for (field, _) in &fields {
        if !names.insert(&field.field) {
            repeated.insert(field.field.clone());
        }
    }
    fields.into_iter().map(move |(field, implementation)| {
        let slot = if repeated.contains(&field.field) {
            format!("variant:{implementation}:{}", field.field)
        } else {
            format!("field:{}", field.field)
        };
        (slot, field, implementation)
    })
}

#[test]
fn field_slots_distinguish_implementations_even_when_their_order_changes() {
    let field = FieldDerivation {
        field: "buyer".into(),
        subject: "Deal.buyer".into(),
        rule: "reference".into(),
        source: Some("main.DEALS".into()),
        columns: vec![],
        keys: vec![],
        premises: vec![],
        cell: None,
    };
    let addresses = |keys: [&str; 2]| {
        let variants = keys.into_iter().map(|key| (field.clone(), CellId::fixture(key))).collect();
        field_slots(variants)
            .map(|(slot, _, cell)| (slot, cell))
            .collect::<BTreeMap<_, _>>()
    };
    let slots = addresses(["buyer.id", "buyer.alternate"]);
    assert_eq!(slots.len(), 2);
    assert_eq!(slots, addresses(["buyer.alternate", "buyer.id"]));
}

/// Sources in a successful proof describe only the chosen combination.
/// The declaration separately watches all candidate table names.
fn selected_bindings(
    mut bindings: BTreeMap<String, String>,
    derived: &super::derivation::Derived,
) -> BTreeMap<String, String> {
    let used = derived.bindings();
    bindings.retain(|_, binding| used.contains(&*binding));
    bindings
}

fn recovery_parts(
    parts: &[super::derivation::DerivedPart],
    slots: &mut Vec<(BindingCell, CellId)>,
    mut slot: impl FnMut(&str) -> BindingCell,
) -> Vec<crate::storage::bindings::RecoveryPart> {
    parts
        .iter()
        .enumerate()
        .map(|(index, part)| {
            let population = slot(&format!("part:{index}"));
            slots.push((population.clone(), part.population));
            crate::storage::bindings::RecoveryPart {
                population,
                binding: part.binding.clone(),
                literals: part.literals.clone(),
                bound: part.bound.clone(),
            }
        })
        .collect()
}

/// The index of every binding of every table of the record by the formula
/// behind its publications (semantics §5.4.2, architecture §3.10 `stored`),
/// computed formulas included; `tq.unused` columns have no formula.
fn stored_formulas(
    store: &crate::storage::Store,
    bindings: &BTreeMap<String, String>,
    reads: &[super::derivation::DerivedRead],
) -> Result<Vec<crate::storage::bindings::StoredFormula>> {
    use crate::storage::bindings::{ReadKind, StoredFormula};
    let mut fetch = store.fetch();
    let mut stored = Vec::new();
    for (table, binding) in bindings {
        let Some(Contract::Representation(representation)) = store
            .physical_binding(binding)?
            .map(|binding| binding.contract)
        else {
            continue;
        };
        // A table of a part of a partition is no read of its own.
        let kind = reads
            .iter()
            .find(|read| read.source == *table)
            .map_or(ReadKind::Part, |read| read.kind);
        for (slot, formula) in columns(store, &representation.selection.cell(store)?)? {
            let formula = crate::semantic_plan::values::stored_key(formula, &mut fetch)?;
            stored.push(StoredFormula {
                formula,
                table: table.clone(),
                slot,
                kind,
                subject: render_formula(store, &formula)?,
                read: None,
                cell: None,
                rule: String::new(),
                field: None,
            });
        }
    }
    Ok(stored)
}

/// A stored formula is named in explanations by at most this many nodes of
/// its rendering: rendering is linear in the cells, never in the unfolded
/// tree of shared subterms.
const STORED_SUBJECT_NODES: usize = 32;

/// A formula rendered over the stored fact (`buyer.country`).
fn render_formula(store: &crate::storage::Store, formula: &CellId) -> Result<String> {
    let mut fetch = store.fetch();
    let term = crate::semantic_plan::subject::term(formula, &mut fetch)?;
    let mut names = |cell: &CellId| super::derivation::metric_name(store, cell);
    crate::recoverability::Deriver {
        columns: &[],
        fetch: &mut fetch,
        names: &mut names,
    }
    .render_within(&term, &mut { STORED_SUBJECT_NODES })
}

/// The properties `require_storage` promises (semantics §5.4): every declared base
/// property visible in the target view; for a fact-valued target (an image
/// or a grouping) its key projections and the visible fields a selected
/// table stores directly.
fn promised_fields(
    store: &crate::storage::Store,
    target: &CellId,
    target_domain: &crate::semantic_plan::domains::Domain,
    visible: &[(String, CellId)],
    bindings: &BTreeMap<String, String>,
) -> Result<Vec<(String, CellId)>> {
    use crate::semantic_plan::subject::{term, term_on, Term};
    let mut fetch = store.fetch();
    let crate::semantic_plan::values::StaticType::Set(dtype) = store.require_result(target)?.r#type
    else {
        return Err("require_storage target must be a dimension".into());
    };
    // A derived set (an image, a grouping, a summary) promises the visible
    // fields stored directly; a set of declared bases only its base
    // properties (computed metrics are computed from them).
    let projections = row_key::fact_projections_on(
        &dtype,
        visible,
        Some(target_domain),
        &mut fetch,
    )?;
    let history = history_binding::materialized_domain(*target, &mut fetch)?;
    let derived = history.is_some()
        || projections.is_some()
        || crate::recoverability::bases(&dtype)?.is_none();
    let mut stored = Vec::new();
    let mut batch = BTreeMap::new();
    if derived {
        for binding in bindings.values() {
            let Some(Contract::Representation(table)) = store
                .physical_binding(binding)?
                .map(|binding| binding.contract)
            else {
                continue;
            };
            for (_, column) in columns(store, &table.selection.cell(store)?)? {
                stored.push(term(&column, &mut fetch)?);
                // The batch belongs to this source. Its two structural
                // projections are needed even without an imported alias.
                if let Some(history) = &history {
                    if let Some((owner, path)) = crate::history::projection(column, &mut fetch)? {
                        if let [role, field] = path.as_slice() {
                            if owner.family == history.family
                                && role == "batch"
                                && matches!(field.as_str(), "generation" | "id")
                                && matches!(crate::semantic_plan::domains::Domain::metric_cell(&column, &mut fetch)?,
                                    Some(source) if source.covers(target_domain)?)
                            {
                                batch
                                    .entry(format!("(history:batch.{field})"))
                                    .or_insert(column);
                            }
                        }
                    }
                }
            }
        }
    }
    // The stable role no longer has a public name. Keep the same promise
    // when it is stored directly or as a component of a state's row key.
    let stable = history
        .as_ref()
        .and_then(|d| d.fields.get("id"))
        .map(|&id| ("(history:id)".to_owned(), id));
    let mut promised = Vec::new();
    for (index, (name, cell)) in visible.iter().chain(stable.as_ref()).enumerate() {
        let projection = projections
            .iter()
            .flatten()
            .any(|(projection, _)| *projection == index);
        let requested = term_on(cell, target_domain, &mut fetch)?;
        // An alias of the private key is a computed metric. The canonical
        // key is added once below, independently of visibility and aliases.
        let declared = match &requested {
            Term::Leaf(leaf) => matches!(
                store.formula(leaf)?.map(|formula| formula.operation),
                Some(Operation::SourceField { key, .. })
                    if key.name != crate::semantic_plan::identity::BASE_KEY_FIELD
            ),
            _ => false,
        };
        let history_field = match &requested {
            Term::Leaf(leaf) if history.is_some() => {
                matches!(
                    store.formula(leaf)?.map(|formula| formula.operation),
                    Some(Operation::HistoryProjection(name)) if name != "batch" && name != "key"
                ) && stored.iter().any(|value| value.contains(&requested))
            }
            _ => false,
        };
        let kept = history_field
            || match &projections {
                Some(_) => projection || stored.contains(&requested),
                None => declared || derived && stored.contains(&requested),
            };
        if kept {
            promised.push((name.clone(), *cell));
        }
    }
    promised.extend(batch);
    Ok(promised)
}

/// Inputs to the solver, including hidden candidates and typed projections.
#[derive(PartialEq)]
pub(super) struct RecoveryProperties {
    pub promised: Vec<(String, CellId)>,
    pub identifying: Identifying,
    pub fact_value: Vec<FactProjection>,
    pub local_key: Option<CellId>,
}

pub(super) fn recovery_properties(
    store: &crate::storage::Store,
    target: &CellId,
    visible: &CellId,
    bindings: &BTreeMap<String, String>,
) -> Result<RecoveryProperties> {
    use crate::semantic_plan::domains::Domain;
    let fields = view_columns(store, visible)?;
    let target_domain = store
        .cell_dimension_domain(target)?
        .ok_or("expected a dimension")?;
    let mut promised = promised_fields(store, target, &target_domain, &fields, bindings)?;
    // A view limits ordinary properties, never the canonical key. Keep it
    // as a property even when two tables have to join by another injection.
    let local_key = match target_domain.nominal_roots().as_deref() {
        Some([root]) => store.cell_base_key(root)?,
        _ => None,
    };
    // A view limits the properties to check. The identity can still use
    // an injective key or a complete set of projections outside it.
    // Include a scalar image’s empty role path as well as tuple components.
    let mut hidden = BTreeSet::new();
    let mut fetch = store.fetch();
    let null =
        crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
    let mut known = Vec::new();
    for (_, cell) in &promised {
        if store.invertibility(cell)?.is_some() {
            known.push(crate::semantic_plan::subject::term(cell, &mut fetch)?);
        }
    }
    if let Some(key) = local_key {
        let term = crate::semantic_plan::subject::term(&key, &mut fetch)?;
        if !known.contains(&term) {
            // The private storage field is the source of the system key.
            // Use one stable public label across roots and namespace views.
            promised.push((crate::semantic_plan::identity::BASE_KEY_LABEL.into(), key));
            known.push(term);
        }
    }
    // A state is addressed by the logical tuple (id, revision). Its ID
    // projection cannot identify it. Use the family key already created
    // with the logical projections, including for a restricted view.
    if let Some(history) = history_binding::materialized_domain(*target, &mut fetch)? {
        if let Some(key) = history
            .state_key
            .or_else(|| history.fields.get("id").copied())
        {
            let term = crate::semantic_plan::subject::term(&key, &mut fetch)?;
            if !known.contains(&term) && store.invertibility(&key)?.is_some() {
                let name = format!("(key:{key})");
                hidden.insert(name.clone());
                promised.push((name, key));
                known.push(term);
            }
        }
    }
    for binding in bindings.values() {
        let Some(Contract::Representation(table)) =
            store.physical_binding(binding)?.map(|b| b.contract)
        else {
            continue;
        };
        for (_, cell) in columns(store, &table.selection.cell(store)?)? {
            if store.invertibility(&cell)?.is_none()
                && !((target_domain.is_image() || target_domain.upper().has_product_type())
                    && row_key::projection(target_domain.upper(), &cell, &null, &mut fetch)?
                        .is_some())
            {
                continue;
            }
            let term = crate::semantic_plan::subject::term(&cell, &mut fetch)?;
            if known.contains(&term) {
                continue;
            }
            let Some(domain) = Domain::metric_cell(&cell, &mut fetch)? else {
                continue;
            };
            if domain.covers(&target_domain)? {
                let name = format!("(key:{cell})");
                hidden.insert(name.clone());
                promised.push((name, cell));
                known.push(term);
            }
        }
    }
    // A union without a common key identifies a fact through its branch.
    if known.is_empty() && union_of_bases(store, target)? {
        promised.push((FACT.into(), *target));
    }
    let (identity, projections) = recovery_identity(store, target, &promised, local_key)?;
    let identity = match identity {
        // Keep only hidden fields used by the proven identity. In particular,
        // overlapping projections and unrelated keys are not extra promises.
        Identifying::All(required) if !hidden.is_empty() => {
            promised.retain(|(name, _)| !hidden.contains(name) || required.contains(name));
            Identifying::All(required)
        }
        Identifying::OneOf(candidates) if !hidden.is_empty() => {
            promised.retain(|(name, _)| !hidden.contains(name) || candidates.contains(name));
            Identifying::Available { candidates, hidden }
        }
        other => other,
    };
    Ok(RecoveryProperties {
        promised,
        identifying: identity,
        fact_value: projections,
        local_key,
    })
}

/// The identity of the recovered fact (semantics §5.4, §5.4.2): the
/// local key followed by other injections ranked by cell. Derivation keeps
/// the first one every table of the record stores. The fact of an image or
/// a by-key result is the value of its key: the tuple of the target
/// projections identifies it.
fn recovery_identity(
    store: &crate::storage::Store,
    target: &CellId,
    fields: &[(String, CellId)],
    local_key: Option<CellId>,
) -> Result<(Identifying, Vec<crate::storage::bindings::FactProjection>)> {
    if let crate::semantic_plan::values::StaticType::Set(dtype) =
        store.require_result(target)?.r#type
    {
        // A set with exactly one fact (a Unit summary): the fact is the unit
        // itself and needs no identifying metric (semantics §5.4).
        let unit =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Unit);
        if !dtype.is_empty()? && dtype.subtype(&unit)? {
            return Ok((Identifying::All(vec![]), vec![]));
        }
        let mut fetch = store.fetch();
        if let Some(projections) = row_key::fact_projections_on(
            &dtype,
            fields,
            store.cell_dimension_domain(target)?.as_ref(),
            &mut fetch,
        )? {
            let projections = projections
                .into_iter()
                .map(|(index, path)| crate::storage::bindings::FactProjection {
                    field: fields[index].0.clone(),
                    path,
                })
                .collect::<Vec<_>>();
            let identifying = projections
                .iter()
                .map(|projection| projection.field.clone())
                .collect();
            return Ok((Identifying::All(identifying), projections));
        }
    }
    if let Some((name, _)) = fields.iter().find(|(_, cell)| cell == target) {
        return Ok((Identifying::All(vec![name.clone()]), vec![]));
    }
    // Prefer the local key. For other injections rank by cells only
    // (architecture §3.10): the least cell of the property under the field
    // (a declared property, or the formula of a derived metric), never the
    // order or the place of declarations.
    let mut fetch = store.fetch();
    let mut ranked = Vec::new();
    for (name, cell) in fields {
        if store.invertibility(cell)?.is_none() {
            continue;
        }
        let rank = match crate::semantic_plan::subject::term(cell, &mut fetch)? {
            crate::semantic_plan::subject::Term::Leaf(leaf) => leaf,
            _ => *cell,
        };
        ranked.push((Some(rank) != local_key, rank, name.clone()));
    }
    if !ranked.is_empty() {
        ranked.sort();
        let candidates = ranked.into_iter().map(|(_, _, name)| name).collect();
        return Ok((Identifying::OneOf(candidates), vec![]));
    }
    let target = match store.require_result(target)?.r#type {
        crate::semantic_plan::values::StaticType::Set(dtype) => dtype.presentation()?,
        _ => return Err("require_storage target must be a dimension".into()),
    };
    Err(format!(
        "{target}: require_storage не восстанавливает идентичность: среди обещанных свойств нет тотальной инъективной метрики; объявите её с inverse = true"
    )
    .into())
}

/// Only unique names in a view can be promised or used directly by
/// automatic recovery. Keep ambiguous names reserved for qualification.
pub(super) fn view_name_counts(members: &[(String, CellId)]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::<String, usize>::new();
    for (name, _) in members {
        *counts.entry(name.clone()).or_default() += 1;
    }
    counts
}

/// The metrics of a target view a requirement can promise: a name selected
/// ambiguously, on several domains (each base of a union), is no property
/// of the target.
fn view_columns(store: &crate::storage::Store, visible: &CellId) -> Result<Vec<(String, CellId)>> {
    match store.require_result(visible)?.value {
        crate::semantic_plan::values::Value::Composition { members, .. } => {
            let counts = view_name_counts(&members);
            Ok(members
                .into_iter()
                .filter(|(name, _)| counts[name] == 1)
                .collect())
        }
        _ => columns(store, visible),
    }
}

/// The field of a recovered union fact.
const FACT: &str = "(факт)";

/// Whether the target is a union of at least two declared bases.
fn union_of_bases(store: &crate::storage::Store, target: &CellId) -> Result<bool> {
    let crate::semantic_plan::values::StaticType::Set(dtype) = store.require_result(target)?.r#type
    else {
        return Ok(false);
    };
    Ok(crate::recoverability::bases(&dtype)?.is_some_and(|bases| bases.len() > 1))
}

/// A lookup remains the same while trying alternative providers.
struct LookupRequest<'a> {
    key: &'a str,
    slot: &'a str,
    subject: &'a str,
    metric: CellId,
    name: &'a str,
    field: &'a str,
    set: &'a str,
    version: Option<CellId>,
}

/// Rule 4 lookups collected for one recovery.
#[derive(Default)]
struct Lookups {
    max_lag: Option<u64>,
    /// By inverse function.
    found: Vec<(CellId, KeyLookup)>,
    slots: Vec<(BindingCell, CellId)>,
    selected: BTreeMap<CellId, CellId>,
    choices: Vec<CellId>,
    /// The keys being recovered, outermost first: (binding, key, name).
    chain: Vec<(String, CellId, String)>,
}

impl Lookups {
    /// A failed alternative cannot lend slots or a nested decision to the
    /// next one. Catalogue subscriptions still cover all attempted keys.
    fn trial(&mut self, check: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let found = self.found.len();
        let slots = self.slots.len();
        let choices = self.choices.len();
        if let Err(error) = check(self) {
            self.found.truncate(found);
            self.slots.truncate(slots);
            for choice in self.choices.drain(choices..) {
                self.selected.remove(&choice);
            }
            return Err(error);
        }
        Ok(())
    }

    fn prove_one(
        &mut self,
        choice: CellId,
        alternatives: Vec<CellId>,
        mut check: impl FnMut(&mut Self, CellId) -> Result<()>,
    ) -> Result<()> {
        let mut errors = Vec::new();
        for candidate in alternatives {
            match self.trial(|proof| check(proof, candidate)) {
                Ok(()) => {
                    self.selected.insert(choice, candidate);
                    self.choices.push(choice);
                    return Ok(());
                }
                Err(CoreError::UnavailableReference(error)) => errors.push(error),
                Err(error) => return Err(error),
            }
        }
        Err(CoreError::UnavailableReference(errors.join("\n")))
    }
}

#[test]
fn nested_choice_rolls_back_a_failed_candidate() -> Result<()> {
    let mut proof = Lookups::default();
    let outer = CellId::fixture("outer");
    let inner = CellId::fixture("inner");
    let bad = CellId::fixture("stale");
    let good = CellId::fixture("current");
    proof.prove_one(outer, vec![bad, good], |trial, candidate| {
        assert!(trial.selected.is_empty() && trial.slots.is_empty());
        trial.prove_one(inner, vec![candidate], |trial, id| {
            trial.slots.push((BindingCell::named("binding", "slot"), id));
            Ok(())
        })?;
        if candidate == bad {
            return Err(CoreError::UnavailableReference("missing".into()));
        }
        Ok(())
    })?;
    assert_eq!(proof.selected, BTreeMap::from([(outer, good), (inner, good)]));
    assert_eq!(proof.slots.len(), 1);
    assert_eq!(proof.slots[0].1, good);
    Ok(())
}

/// Only a requirement freezes choices. Preserve the untouched subgraphs
/// of the automatic implementation, rebuilding shared parents once.
fn specialize(
    cell: CellId,
    selected: &BTreeMap<CellId, CellId>,
    memo: &mut BTreeMap<CellId, CellId>,
) -> Result<CellId> {
    if let Some(&known) = memo.get(&cell) {
        return Ok(known);
    }
    let store = &crate::context::current().store;
    let result = if let Some(&candidate) = selected.get(&cell) {
        specialize(candidate, selected, memo)?
    } else {
        let dependencies = store.recipe_dependencies(&cell)?;
        if dependencies.choices.is_empty() {
            return Ok(cell);
        }
        // The dependency walk stops at a choice, including the root.
        if dependencies.choices.contains(&cell) {
            return Err(CoreError::Internal("unproven implementation choice".into()));
        }
        let mut formula = store.require_cell(&cell)?.formula.clone();
        for input in &mut formula.inputs {
            if let CellInput::Cell(id) = input {
                *id = specialize(*id, selected, memo)?;
            }
        }
        complete(formula)?
    };
    memo.insert(cell, result);
    Ok(result)
}

/// The automatic explanation describes all alternatives. A requirement
/// names only the slots and inverse keys of the proven implementation.
fn selected_evidence(
    field: &mut FieldDerivation,
    cell: CellId,
    parts: &[super::derivation::DerivedPart],
) -> Result<()> {
    let store = &crate::context::current().store;
    field.keys = store.recipe_dependencies(&cell)?.keys.iter()
        .map(|key| super::derivation::metric_name(store, key))
        .collect::<Result<_>>()?;
    let mut columns = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut pending = vec![cell];
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let entry = store.require_cell(&id)?;
        match &entry.formula.operation {
            Operation::ImplementationColumn(name) | Operation::ImplementationSlot(name) => {
                if parts.is_empty() {
                    columns.insert(name.clone());
                } else if let Some(CellInput::Cell(read)) = entry.formula.inputs.first() {
                    if let Operation::ImplementationRead(binding) = &store.require_cell(read)?.formula.operation {
                        if let Some(part) = parts.iter().find(|part| &part.binding == binding) {
                            columns.insert(format!("{}.{name}", part.source));
                        }
                    }
                }
            }
            _ => pending.extend(recipe_inputs(&entry).1),
        }
    }
    field.columns.retain(|column| columns.contains(column));
    Ok(())
}

/// A recovery after its tables were resolved again.
enum Refresh {
    Ready(CellName, Recovery),
    /// A named table failed: (target, failed table). The table reports its
    /// own cause; readers of the target get it without a second diagnostic.
    Failed(CellId, CellId),
}

/// Every implementation slot name of a derived recovery.
pub(super) fn recovery_slots(recovery: &Recovery, key: &str) -> Vec<BindingCell> {
    fn add(recovery: &Recovery, out: &mut Vec<BindingCell>) {
        out.extend([recovery.target.clone(), recovery.target_selection.clone()]);
        for part in &recovery.parts {
            out.push(part.population.clone());
        }
        for read in &recovery.reads {
            out.push(read.population.clone());
            out.extend(read.fields.iter().filter_map(|field| field.cell.clone()));
        }
        out.extend(
            recovery
                .stored
                .iter()
                .filter(|stored| stored.field.is_none())
                .filter_map(|stored| stored.cell.clone()),
        );
        for lookup in &recovery.lookups {
            add(&lookup.recovery, out);
        }
    }
    let mut out = vec![BindingCell::named(key, "visible")];
    add(recovery, &mut out);
    out
}

/// Publishes the implementation slots of a recovery and returns the
/// formula of its declaration cell.
pub(super) fn recovery_formula(
    store: &crate::storage::Store,
    key: &str,
    declaration: Recovery,
    slots: Vec<(BindingCell, CellId)>,
    origin: &NameOwner,
) -> Result<(Operation, Vec<CellInput>)> {
    // The target comes first: a published binding answers for it.
    let target = match slots.iter().find(|(slot, _)| *slot == declaration.target) {
        Some((_, cell)) => *cell,
        None => declaration.target.cell(store)?,
    };
    let mut inputs = vec![CellInput::Cell(target)];
    for (slot, cell) in slots {
        store.cell_put_name(
            &slot.0,
            &CellName {
                source: None,
                cell,
                metadata: NameMetadata::new(origin.clone(), NameProvenance::ImplementationInput),
            },
        )?;
        inputs.push(CellInput::Cell(cell));
    }
    for table in &declaration.tables {
        inputs.push(CellInput::Name(table.clone()));
    }
    let sources = declaration.sources.values().collect::<BTreeSet<_>>();
    for source in sources {
        inputs.push(CellInput::Name(CellNameKey::Project(ProjectName::Binding(
            source.clone(),
        ))));
        inputs.push(CellInput::Name(Recovery::source_name(source)));
    }
    // A reference follows the implementation of its set and the tables it names.
    fn referenced(recovery: &Recovery, inputs: &mut Vec<CellInput>) {
        for lookup in &recovery.lookups {
            let mut names = lookup.declaration.iter().cloned().collect::<Vec<_>>();
            names.extend(lookup.recovery.tables.iter().cloned());
            names.extend(
                lookup
                    .recovery
                    .sources
                    .values()
                    .map(|source| Recovery::source_name(source)),
            );
            for name in names {
                let input = CellInput::Name(name);
                if !inputs.contains(&input) {
                    inputs.push(input);
                }
            }
            referenced(&lookup.recovery, inputs);
        }
    }
    referenced(&declaration, &mut inputs);
    Ok((
        Operation::ImplementationRecovery {
            binding: key.into(),
            recovery: Box::new(declaration),
        },
        inputs,
    ))
}

fn save_recovery_dependencies<'a>(
    store: &crate::storage::Store,
    name: &CellNameKey,
    root: &mut CellName,
    recovery: &Recovery,
    selected: impl Iterator<Item = &'a String>,
    catalog: Vec<CellNameKey>,
) -> Result<()> {
    let mut formula = store
        .formula(&root.cell)?
        .ok_or("missing recovery dependency formula")?;
    formula.inputs.retain(|input| match input {
        CellInput::Name(CellNameKey::Project(ProjectName::BaseKey(_))) => false,
        CellInput::Name(CellNameKey::Project(ProjectName::RecoverySource(key))) => {
            !key.starts_with("catalog:")
        }
        CellInput::Name(CellNameKey::Project(ProjectName::Binding(key))) => {
            recovery.sources.values().any(|source| source == key)
        }
        _ => true,
    });
    formula
        .inputs
        .extend(catalog.into_iter().map(CellInput::Name));
    formula.inputs.extend(selected.map(|binding| {
        CellInput::Name(CellNameKey::Project(ProjectName::Binding(binding.clone())))
    }));
    let cell = complete(formula)?;
    if cell != root.cell {
        root.cell = cell;
        store.cell_put_name(name, root)?;
    }
    Ok(())
}

fn reject_recovery(
    store: &crate::storage::Store,
    name: CellNameKey,
    metadata: NameMetadata,
    diagnostic: &CellNameKey,
    error: CoreError,
) -> Result<()> {
    if error.invalidates_command() {
        return Err(error);
    }
    if let Some(location) = metadata.definition() {
        let cell = complete(CellFormula {
            operation: Operation::Error(error.to_string()),
            inputs: vec![],
        })?;
        store.cell_put_name(
            diagnostic,
            &CellName {
                source: None,
                cell,
                metadata: NameMetadata::diagnostic_name(
                    metadata.owner_origin(),
                    DiagnosticSite::from(location.clone()),
                    DiagnosticSubject::Name(name),
                ),
            },
        )?;
    }
    Ok(())
}
