//! Published tables and `from` (reverse-sources.md): typed physical
//! contracts, separately from logical cells.
use super::*;
use crate::lua_boundary::{DimensionInput, DisplayScope, ExpressionSite, TableDeclaration};
use crate::storage::{
    bindings::*, CellInput, CellNameKey, CellUser, DiagnosticSubject, ProjectName,
};

fn binding_key(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::storage::canonical_key(value)?)
    ))
}

/// The binding key of the table object `(namespace, name)`: an object key
/// admits one publication, so `from` addresses it before it is published.
fn table_key(namespace: &str, name: &str) -> Result<String> {
    binding_key(&("table", namespace, name))
}

/// A `from` entry that is not a published table.
const NOT_A_TABLE: &str =
    "from принимает только опубликованные таблицы; опубликуйте таблицу присваиванием в namespace";

impl Graph {
    fn physical_selection(
        &self,
        domain: &CellId,
        scope: &DisplayScope,
    ) -> Result<(CellId, crate::scope::FileScope)> {
        let (scope_cell, context) = self.file_scope_value_for(scope, None)?;
        let file_scope = Self::selection_scope_key_for(scope, None);
        let formula = CellFormula {
            operation: Operation::Interface(cell_operation::Interface::new(
                cell_operation::AccessScope {
                    key: file_scope.clone(),
                    qualified: scope.namespace.is_some(),
                },
            )),
            inputs: vec![
                CellInput::Cell(domain.clone()),
                CellInput::Cell(scope_cell),
                CellInput::Name(file_scope.clone()),
            ],
        };
        let selected = cell_evaluator()?.select_decision(
            &formula,
            |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
            |cell| {
                crate::context::with(|c| {
                    Ok((
                        c.store
                            .cell_formula(cell)?
                            .ok_or("missing physical selection input")?,
                        c.store.cell_result_required(cell)?,
                    ))
                })
            },
        )?;
        if let Some(entries) = selected.response.entries() {
            if let Some((name, _)) = entries.iter().find(|(_, entry)| entry.best.len() > 1) {
                return Err(format!("ambiguous metric {name} in physical contract").into());
            }
        }
        Ok((complete(selected.formula)?, context))
    }
    fn physical_publish(
        &self,
        key: &str,
        root: CellId,
        contract: Contract,
        origin: NameOwner,
        definition: Option<crate::lua_boundary::DeclarationLocation>,
    ) -> Result<()> {
        crate::context::with(|c| {
            c.store.cell_check_export(
                &CellNameKey::Project(ProjectName::Binding(key.into())),
                None,
            )?;
            c.store
                .stage_physical_binding(key, root, contract, origin, definition)
        })
    }

    /// `ns.NAME = t` (reverse-sources.md «Таблица»): the table object with
    /// all of its columns. Any failed column rejects the whole declaration.
    /// Returns the table cell, the object of `(namespace, name)`, or the
    /// failed cell of a column whose own diagnostic already reports the
    /// cause (semantics §5.3): the table forwards it without a second one.
    pub(super) fn publish_table(
        &mut self,
        namespace: &str,
        name: &str,
        table: TableDeclaration,
        location: &DeclarationLocation,
    ) -> Result<std::result::Result<CellId, CellId>> {
        if let Some(previous) = &table.published {
            return Err(format!(
                "таблица уже опубликована как {previous}; локальную таблицу публикуют один раз"
            )
            .into());
        }
        let catalog = table.catalog.is_some();
        let (storage, explicit) = match (&table.storage, &table.catalog) {
            (Some(storage), None) => {
                let binding = declaration_syntax::table_binding(storage)?;
                (
                    Storage::Table {
                        database: binding.database,
                        table: binding.table,
                        key: binding.key.clone(),
                    },
                    binding.key,
                )
            }
            (None, Some(options)) => (
                Storage::Finite {
                    rows: declaration_syntax::catalog_rows(options)?,
                },
                None,
            ),
            _ => return Err(CoreError::Internal("table has no storage".into())),
        };
        let message = if catalog {
            "catalog requires a dimension schema"
        } else {
            "materialized_as expects a dimension"
        };
        let domain = self.syntax_cell(table.domain.ok_or(message)?)?;
        self.require_binding_dimension(&domain, message)?;
        let stored = match crate::context::with(|c| c.store.cell_result_required(&domain))?.r#type {
            crate::semantic_plan::values::StaticType::Set(dtype) => dtype,
            _ => return Err(message.into()),
        };
        let mut names = Vec::new();
        let mut cells = Vec::new();
        let mut unused = Vec::new();
        let mut columns_at = Vec::new();
        for column in &table.columns {
            if column.unused {
                unused.push(column.name.clone());
                continue;
            }
            let cell =
                self.scalar_argument(column.value.as_ref().ok_or("table column has no formula")?)?;
            // A failed column keeps its own diagnostic; the table built
            // over it fails with that cause and follows its repair.
            let failed = self.error_message(&cell)?.is_some();
            // A column is a formula over the fact of a row.
            let over_rows = failed
                || match crate::context::with(|c| c.store.cell_result_required(&cell))?.r#type {
                    crate::semantic_plan::values::StaticType::Metric(dtype) => {
                        stored.subtype(&dtype.domain)?
                    }
                    _ => false,
                };
            if !over_rows {
                return Err(format!(
                    "колонка {} должна быть формулой над фактом хранимого множества",
                    column.name
                )
                .into());
            }
            names.push(column.name.clone());
            cells.push(cell);
            columns_at.push((column.name.clone(), cell, column.location.clone()));
        }
        if let Some(column) = explicit
            .iter()
            .flatten()
            .find(|column| unused.contains(column))
        {
            return Err(format!(
                "колонка {column} помечена tq.unused и не может быть ключом строки"
            )
            .into());
        }
        let selection = complete(CellFormula {
            operation: Operation::Composition(names),
            inputs: cells.iter().copied().map(CellInput::Cell).collect(),
        })?;
        if let Storage::Finite { rows } = &storage {
            if self.error_message(&selection)?.is_none() {
                self.validate_catalog_rows(rows, &selection)?;
            }
        }
        let origin = crate::context::with(|c| c.store.name_owner(Some(location)))?;
        let key = table_key(namespace, name)?;
        let root = complete(CellFormula {
            operation: Operation::ImplementationRepresentation {
                binding: key.clone(),
                table: storage.table().map(|(_, table)| table.to_owned()),
                key: explicit,
            },
            inputs: vec![CellInput::Cell(selection), CellInput::Cell(domain)],
        })?;
        // A failed table is still published, so warm and cold builds agree and
        // a repair upstream reaches it. Its own error is reported at the
        // publication; one inherited from a column at that column only.
        let (_, scope) = self.file_scope_value_for(&table.scope, Some(&location.path))?;
        let row_inverse = table
            .row_inverse
            .as_ref()
            .map(|argument| self.scalar_argument(argument))
            .transpose()?;
        if let Some(failed) = row_inverse.filter(|cell| {
            self.error_message(cell)
                .map(|error| error.is_some())
                .unwrap_or(true)
        }) {
            return Ok(Err(failed));
        }
        let contract = crate::context::with(|c| {
            Ok::<_, CoreError>(Representation {
                domain: c
                    .store
                    .physical_input(&key, "domain", domain, origin.clone())?,
                selection: c
                    .store
                    .physical_input(&key, "selection", selection, origin.clone())?,
                scope,
                storage,
                name: format!("{namespace}.{name}"),
                unused,
                row_inverse: row_inverse
                    .map(|cell| {
                        c.store
                            .physical_input(&key, "row_inverse", cell, origin.clone())
                    })
                    .transpose()?,
            })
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
        self.physical_publish(
            &key,
            root,
            Contract::Representation(contract),
            origin,
            Some(location.clone()),
        )?;
        Ok(Ok(root))
    }

    /// Catalog records are keyed by column names; each value belongs to the
    /// result type of its column formula, an absent value is null.
    fn validate_catalog_rows(
        &self,
        rows: &[BTreeMap<String, crate::datum::Datum>],
        selection: &CellId,
    ) -> Result<()> {
        let members = crate::context::with(|c| columns(&c.store, selection))?;
        let mut types = BTreeMap::new();
        for (name, cell) in &members {
            let result = crate::context::with(|c| c.store.cell_result_required(cell))?;
            let crate::semantic_plan::values::StaticType::Metric(dtype) = result.r#type else {
                return Err("catalog columns must be metrics".into());
            };
            types.insert(name.clone(), dtype.result);
        }
        for row in rows {
            for name in row.keys() {
                if !types.contains_key(name) {
                    return Err(format!("catalog record names no column {name}").into());
                }
            }
            for (name, dtype) in &types {
                let value = row.get(name).cloned().unwrap_or_default();
                let accepts = self.with_builtin_types(|builtins| {
                    crate::membership::accepts(dtype, &value, builtins)
                })?;
                if !accepts {
                    return Err(format!("catalog value does not belong to column {name}").into());
                }
            }
        }
        Ok(())
    }

    /// `D:from { tables }`: every promised property of `D` must be
    /// recoverable from the selected tables (semantics §5.4). The tables are
    /// read through their object Names, so the declaration does not depend
    /// on which modules have executed: the contract is derived after the
    /// wave, when every published table is known (`publish_recoveries`).
    pub(super) fn binding_from(
        &mut self,
        site: &ExpressionSite,
        target: DimensionInput,
        target_scope: &DisplayScope,
        tables: Vec<Option<DimensionInput>>,
    ) -> Result<()> {
        let target = self.syntax_cell(target)?;
        self.require_binding_dimension(&target, "from target must be a dimension")?;
        if tables.is_empty() {
            return Err("from ожидает непустой список опубликованных таблиц".into());
        }
        let store = &crate::context::current().store;
        let mut objects = Vec::new();
        let mut bindings = BTreeMap::new();
        for table in tables {
            let key = match table.ok_or(NOT_A_TABLE)? {
                DimensionInput::Name {
                    key: key @ CellNameKey::Object { .. },
                } => key,
                other => {
                    let cell = self.syntax_cell(other)?;
                    if self.error_message(&cell)?.is_some() {
                        return self.declare_failed_recovery(site, target, cell);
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
            "recovery",
            &origin.declared_by,
            &target,
            &target_view,
            &bindings,
        ))?;
        // Derived in `publish_recoveries` once the tables are known.
        let slots = vec![
            (BindingCell::named(&key, "target"), target),
            (BindingCell::named(&key, "target_selection"), visible),
            (BindingCell::named(&key, "decoded"), target),
            (BindingCell::named(&key, "visible"), visible),
        ];
        let declaration = Recovery {
            target: slots[0].0.clone(),
            target_selection: slots[1].0.clone(),
            target_view,
            identity: String::new(),
            fact_value: vec![],
            decoded: slots[2].0.clone(),
            sources: bindings,
            fields: vec![],
            tables: objects,
            lookups: vec![],
        };
        let name = declaration.name(&key);
        store.cell_check_export(&name, None)?;
        let metadata = NameMetadata::new(
            origin.clone(),
            NameProvenance::RecoveryDeclaration(site.location.clone()),
        );
        // The stored predecessor, even while its module re-executes and is
        // about to declare it again: an unchanged request keeps its derived
        // contract and creates no cells.
        if let Some(root) = store.cell_stored_name(&name)? {
            let previous = store.recovery_recipe(&root.cell)?;
            let same = previous.tables == declaration.tables
                && previous.sources == declaration.sources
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
                    name: format!("binding_from:{key}"),
                };
                let binding = CellNameKey::Project(ProjectName::Binding(key));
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
        target_view: crate::scope::FileScope,
        bindings: BTreeMap<String, String>,
    ) -> Result<(Recovery, Vec<(BindingCell, CellId)>)> {
        let store = &crate::context::current().store;
        let fields = columns(store, &visible)?;
        let promised = promised_fields(store, &target, &fields, &bindings)?;
        let (identity, fact_value) = recovery_identity(store, &target, &promised)?;
        let derived = self.derive_recovery(&target, &promised, &bindings)?;
        let target_selection = complete(CellFormula {
            operation: Operation::Composition(
                promised.iter().map(|(name, _)| name.clone()).collect(),
            ),
            inputs: promised
                .iter()
                .map(|(_, cell)| CellInput::Cell(*cell))
                .collect(),
        })?;
        let mut slots = vec![
            (BindingCell::named(key, "target"), target),
            (
                BindingCell::named(key, "target_selection"),
                target_selection,
            ),
            (BindingCell::named(key, "decoded"), derived.population),
            (BindingCell::named(key, "visible"), visible),
        ];
        let mut derivations = Vec::new();
        let mut lookups = Vec::new();
        let mut errors = Vec::new();
        for (mut field, implementation) in derived.fields {
            let slot = BindingCell::named(key, &format!("field:{}", field.field));
            field.cell = Some(slot.clone());
            slots.push((slot, implementation));
            for function in store.inverse_functions(&implementation)? {
                if lookups
                    .iter()
                    .any(|(known, _): &(CellId, KeyLookup)| *known == function)
                {
                    continue;
                }
                match self.key_lookup(key, lookups.len(), &field.subject, function, &bindings)? {
                    Ok((lookup, lookup_slots)) => {
                        slots.extend(lookup_slots);
                        lookups.push((function, lookup));
                    }
                    Err(error) => errors.push(error),
                }
            }
            derivations.push(field);
        }
        if !errors.is_empty() {
            return Err(errors.join("\n").into());
        }
        let lookups = lookups.into_iter().map(|(_, lookup)| lookup).collect();
        let declaration = Recovery {
            target: slots[0].0.clone(),
            target_selection: slots[1].0.clone(),
            target_view,
            identity,
            fact_value,
            decoded: slots[2].0.clone(),
            sources: bindings,
            fields: derivations,
            tables: vec![],
            lookups,
        };
        Ok((declaration, slots))
    }

    /// Rule 4 (semantics §5.4.1): exactly one selected table stores the
    /// inverse key `function` on its exact domain. It is read as the
    /// implementation of that key: the found fact's identity and the key.
    fn key_lookup(
        &self,
        key: &str,
        index: usize,
        subject: &str,
        function: CellId,
        bindings: &BTreeMap<String, String>,
    ) -> Result<std::result::Result<(KeyLookup, Vec<(BindingCell, CellId)>), String>> {
        let store = &crate::context::current().store;
        let mut fetch = |id: &CellId| {
            Ok((
                store
                    .cell_formula(id)?
                    .ok_or("missing inverse key formula")?,
                store.cell_result_required(id)?,
            ))
        };
        let (formula, value) = fetch(&function)?;
        let domain = crate::semantic_plan::domains::Domain::metric(&formula, &value, &mut fetch)?
            .ok_or("inverse lookup requires a metric domain")?;
        let metric = store.physical_declared_metric(&function)?;
        let name = super::derivation::metric_name(store, &metric)?;
        let field = match store
            .cell_formula(&metric)?
            .map(|formula| formula.operation)
        {
            Some(Operation::SourceField { key, .. }) => key.name,
            _ => "key".into(),
        };
        let mut found = Vec::new();
        for (label, binding) in bindings {
            let Some(Contract::Representation(table)) = store
                .physical_binding(binding)?
                .map(|binding| binding.contract)
            else {
                continue;
            };
            let stored = table.domain.cell(store)?;
            let Some(candidate) = store.cell_dimension_domain(&stored)? else {
                continue;
            };
            if !domain.equivalent(&candidate)? {
                continue;
            }
            let one = BTreeMap::from([(label.clone(), binding.clone())]);
            if self
                .derive_recovery(&stored, &[(field.clone(), metric)], &one)
                .is_ok()
            {
                found.push((label.clone(), binding.clone(), stored));
            }
        }
        let (label, binding, stored) = match found.len() {
            1 => found.pop().expect("one table"),
            0 => {
                return Ok(Err(format!(
                    "{subject}: нет физической реализации {name} среди выбранных источников"
                )))
            }
            _ => {
                return Ok(Err(format!(
                "{subject}: несколько физических реализаций {name} среди выбранных источников ({})",
                found
                    .iter()
                    .map(|(label, ..)| label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )))
            }
        };
        // The found fact is identified as every recovery of its set does.
        let mut fields = vec![(field.clone(), metric)];
        let one = BTreeMap::from([(label.clone(), binding.clone())]);
        let Some(Contract::Representation(table)) = store
            .physical_binding(&binding)?
            .map(|binding| binding.contract)
        else {
            return Err("selected table no longer exists".into());
        };
        for (_, column) in columns(store, &table.selection.cell(store)?)? {
            let crate::recoverability::Term::Leaf(leaf) =
                crate::recoverability::term(&column, &mut fetch)?
            else {
                continue;
            };
            let Some(Operation::SourceField { key: declared, .. }) =
                store.cell_formula(&leaf)?.map(|formula| formula.operation)
            else {
                continue;
            };
            if store.invertibility(&leaf)?.is_some()
                && !fields.iter().any(|(name, _)| *name == declared.name)
            {
                fields.push((declared.name, leaf));
            }
        }
        let (identity, _) = recovery_identity(store, &stored, &fields)?;
        fields.retain(|(name, cell)| *name == identity || *cell == metric);
        let derived = match self.derive_recovery(&stored, &fields, &one) {
            Ok(derived) => derived,
            Err(error) if error.invalidates_command() => return Err(error),
            Err(error) => return Ok(Err(error.to_string())),
        };
        let slot = |name: &str| BindingCell::named(key, &format!("lookup:{index}:{name}"));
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
            (slot("target"), stored),
            (slot("target_selection"), target_selection),
            (slot("decoded"), derived.population),
        ];
        let mut derivations = Vec::new();
        for (mut derivation, implementation) in derived.fields {
            let field_slot = slot(&format!("field:{}", derivation.field));
            derivation.cell = Some(field_slot.clone());
            slots.push((field_slot, implementation));
            derivations.push(derivation);
        }
        let recovery = Recovery {
            target: slots[0].0.clone(),
            target_selection: slots[1].0.clone(),
            target_view: Default::default(),
            identity,
            fact_value: vec![],
            decoded: slots[2].0.clone(),
            sources: one,
            fields: derivations,
            tables: vec![],
            lookups: vec![],
        };
        Ok(Ok((
            KeyLookup {
                key: metric,
                table: label,
                recovery,
            },
            slots,
        )))
    }

    /// The properties a declaration promises, before its fields are derived.
    fn claimed(&self, key: &str, mut recovery: Recovery) -> Result<Recovery> {
        let store = &crate::context::current().store;
        let Some(visible) = store.cell_get_name(&BindingCell::named(key, "visible").0)? else {
            return Ok(recovery);
        };
        let target = recovery.target.cell(store)?;
        let crate::semantic_plan::values::StaticType::Set(dtype) =
            store.cell_result_required(&target)?.r#type
        else {
            return Ok(recovery);
        };
        // Only a declaration that selects a table of its set claims its
        // properties; one over unrelated tables claims nothing.
        let Some(domain) = store.cell_dimension_domain(&target)? else {
            return Ok(recovery);
        };
        let mut represented = false;
        for binding in recovery.sources.values() {
            if let Some(Contract::Representation(table)) = store
                .physical_binding(binding)?
                .map(|binding| binding.contract)
            {
                if let Some(stored) = store.cell_dimension_domain(&table.domain.cell(store)?)? {
                    represented |= domain.equivalent(&stored)?;
                }
            }
        }
        if !represented {
            return Ok(recovery);
        }
        let target_name = dtype.presentation()?;
        let fields = columns(store, &visible.cell)?;
        let promised = promised_fields(store, &target, &fields, &recovery.sources)?;
        recovery.fields = promised
            .into_iter()
            .map(|(name, _)| FieldDerivation {
                subject: format!("{target_name}.{name}"),
                field: name,
                rule: String::new(),
                source: None,
                columns: vec![],
                premises: vec![],
                keys: vec![],
                cell: None,
            })
            .collect();
        Ok(recovery)
    }

    /// Tables are read through Names, so a changed table reaches its
    /// recoveries without re-executing Lua: the contract is derived again
    /// from the current tables (architecture §3.10).
    fn refresh_recovery(
        &self,
        name: &CellNameKey,
        mut root: CellName,
        recovery: Recovery,
    ) -> Result<Refresh> {
        let CellNameKey::Project(ProjectName::Recovery { binding: key, .. }) = name else {
            return Ok(Refresh::Ready(root, recovery));
        };
        let store = &crate::context::current().store;
        let Some(visible) = store.cell_get_name(&BindingCell::named(key, "visible").0)? else {
            return Ok(Refresh::Ready(root, recovery));
        };
        // The named tables, as they are published now.
        let mut bindings = BTreeMap::new();
        for object in &recovery.tables {
            let (namespace, table) = object.member().expect("an object key");
            let label = format!("{namespace}.{table}");
            let Some(bound) = store.cell_get_name(object)? else {
                return Err(format!("таблица {label} не опубликована").into());
            };
            if self.error_message(&bound.cell)?.is_some() {
                return Ok(Refresh::Failed(recovery.target.cell(store)?, bound.cell));
            }
            match store
                .cell_formula(&bound.cell)?
                .map(|formula| formula.operation)
            {
                Some(Operation::ImplementationRepresentation { binding, .. })
                    if binding == table_key(&namespace.to_string(), table)? =>
                {
                    bindings.insert(label, binding);
                }
                Some(Operation::ImplementationRepresentation { .. }) => {
                    return Err(
                        format!("{label}: from выбирает таблицу по имени её публикации").into(),
                    )
                }
                _ => return Err(NOT_A_TABLE.into()),
            }
        }
        let (mut declaration, slots) = self.recovery_contract(
            key,
            recovery.target.cell(store)?,
            visible.cell,
            recovery.target_view.clone(),
            bindings,
        )?;
        declaration.tables = recovery.tables.clone();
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
        let (operation, inputs) =
            recovery_formula(store, key, declaration.clone(), slots, &origin)?;
        root.cell = complete(CellFormula { operation, inputs })?;
        store.cell_put_name(name, &root)?;
        Ok(Refresh::Ready(root, declaration))
    }

    /// A recovery over a failed source is still declared for its target. Its
    /// value is the source's Error, so readers of the target get that cause
    /// instead of a missing implementation. The source reports the cause.
    fn declare_failed_recovery(
        &mut self,
        site: &ExpressionSite,
        target: CellId,
        failure: CellId,
    ) -> Result<()> {
        let cause = self
            .error_message(&failure)?
            .ok_or("failed from source has no error")?;
        let origin = crate::context::with(|c| c.store.name_owner(site.location.as_ref()))?;
        let key = binding_key(&(
            "failed_recovery",
            &origin.declared_by,
            &target,
            &site.reference,
        ))?;
        let cell = complete(CellFormula {
            operation: Operation::Error(cause),
            inputs: vec![CellInput::Cell(target), CellInput::Cell(failure)],
        })?;
        crate::context::with(|c| {
            let name = CellNameKey::Project(ProjectName::Binding(key));
            c.store.cell_check_export(&name, None)?;
            c.store.cell_put_name(
                &name,
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        origin,
                        NameProvenance::PhysicalBinding {
                            kind: crate::storage::bindings::BindingKind::Recovery,
                            definition: site.location.clone(),
                        },
                    ),
                },
            )
        })
    }

    fn require_binding_dimension(&self, cell: &CellId, message: &str) -> Result<()> {
        let result = crate::context::with(|c| c.store.cell_result_required(cell))?;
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
        let mut pending = std::mem::take(&mut self.affected_recoveries);
        if pending.is_empty() {
            return Ok(());
        }
        let store = &crate::context::current().store;
        let mut declarations: BTreeMap<String, (CellNameKey, CellName, Recovery)> = BTreeMap::new();
        let mut refresh_failures = BTreeMap::new();
        let mut failed_tables = BTreeMap::new();
        let mut widened = false;
        loop {
            let Some(name) = pending.pop_first() else {
                // `from` declarations of one set decide their ambiguity
                // together: a changed one wakes the others of its set.
                if widened {
                    break;
                }
                widened = true;
                let mut domains = Vec::new();
                for (_, (_, _, recovery)) in &declarations {
                    if let Some(domain) =
                        store.cell_dimension_domain(&recovery.target.cell(store)?)?
                    {
                        domains.push(domain);
                    }
                }
                for (other, entry) in store.all_recovery_names()? {
                    let CellNameKey::Project(ProjectName::Recovery { binding, .. }) = &other else {
                        continue;
                    };
                    if declarations.contains_key(binding)
                        || store.cell_declaration_retiring(entry.metadata.owner(), &other)
                    {
                        continue;
                    }
                    let recovery = store.recovery_recipe(&entry.cell)?;
                    let Some(domain) =
                        store.cell_dimension_domain(&recovery.target.cell(store)?)?
                    else {
                        continue;
                    };
                    for known in &domains {
                        if known.equivalent(&domain)? {
                            pending.insert(other.clone());
                            break;
                        }
                    }
                }
                continue;
            };
            let CellNameKey::Project(ProjectName::Recovery { source, binding }) = &name else {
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
                match self.refresh_recovery(&name, root.clone(), recovery.clone()) {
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
            declarations.insert(binding.clone(), (name.clone(), root, recovery));
            // A changed validity can affect anyone who has selected the
            // source, even if its candidate declaration still looks the same.
            for user in store.name_users(&Recovery::source_name(source))? {
                if let CellUser::Cell(cell) = user {
                    let formula = store.cell_formula(&cell)?.ok_or("missing recovery user")?;
                    if let Operation::ImplementationRecovery { binding, recovery } =
                        formula.operation
                    {
                        pending.insert(recovery.name(&binding));
                    }
                }
            }
        }

        let mut candidates = declarations.keys().cloned().collect::<BTreeSet<_>>();
        let mut rejected = BTreeMap::new();
        // A declaration whose fields fail still claims its properties: the
        // ambiguity with another `from` of its set is reported first.
        let mut claims = BTreeMap::new();
        for key in refresh_failures.keys() {
            let (_, _, recovery) = &declarations[key];
            claims.insert(key.clone(), self.claimed(key, recovery.clone())?);
        }
        for key in refresh_failures.keys() {
            candidates.remove(key);
        }
        for key in failed_tables.keys() {
            candidates.remove(key);
        }
        // Several `from` for one set and one property are ambiguous; they are
        // never ordered (reverse-sources.md «Восстановление»).
        let mut others = store
            .published_bindings(crate::storage::bindings::BindingKind::Recovery)?
            .into_iter()
            .filter_map(|(key, binding)| match binding.contract {
                Contract::Recovery(recovery) if !declarations.contains_key(&key) => {
                    Some((key, recovery))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        others.extend(
            declarations
                .iter()
                .filter(|(key, _)| candidates.contains(*key))
                .map(|(key, (_, _, recovery))| (key.clone(), recovery.clone())),
        );
        others.extend(
            claims
                .iter()
                .map(|(key, claim)| (key.clone(), claim.clone())),
        );
        for (key, (_, _, recovery)) in &declarations {
            let recovery = match claims.get(key) {
                Some(claim) => claim,
                None if candidates.contains(key) => recovery,
                None => continue,
            };
            if let Some(error) = ambiguous_recovery(store, key, recovery, &others)? {
                candidates.remove(key);
                rejected.insert(key.clone(), error);
            }
        }
        for (key, error) in refresh_failures {
            rejected.entry(key).or_insert(error);
        }
        // Reject invalid inputs and decoder formulas independently of lookup
        // selection, before they can make another recovery ambiguous.
        for (key, (_, _, recovery)) in &declarations {
            if !candidates.contains(key) {
                continue;
            }
            if let Err(error) = store.physical_validate_decoder_inputs(recovery) {
                candidates.remove(key);
                rejected.insert(key.clone(), error);
            }
        }
        let mut column_failures = BTreeMap::new();
        for key in &candidates {
            if let Err(error) = store.physical_validate_columns(&declarations[key].2) {
                column_failures.insert(key.clone(), error);
            }
        }
        candidates.retain(|key| !column_failures.contains_key(key));
        let dependencies = loop {
            let available = |key: &str| {
                if declarations.contains_key(key) {
                    Ok(candidates.contains(key))
                } else {
                    store.physical_is_declared(key)
                }
            };
            let mut failures = BTreeMap::new();
            let mut dependencies = BTreeMap::new();
            for key in &candidates {
                match store.physical_validate_decoder(key, &declarations[key].2, available) {
                    Ok(check) if check.ambiguities.is_empty() => {
                        dependencies.insert(key.clone(), check.dependencies);
                    }
                    Ok(check) => {
                        failures.insert(key.clone(), check.ambiguities);
                    }
                    Err(error) if error.invalidates_command() => return Err(error),
                    Err(error) => {
                        failures.insert(key.clone(), vec![error]);
                    }
                }
            }
            if failures.is_empty() {
                break dependencies;
            }
            // Missing or cyclic lookup dependencies may eliminate an apparent
            // ambiguity. Even when all failures are ambiguous, exclude those
            // whose ambiguity relies on valid candidates before their users.
            let hard_failure = failures
                .values()
                .flatten()
                .any(|error| inverse_ambiguity(error).is_none());
            let mut rejected_now = BTreeMap::new();
            for (key, errors) in &failures {
                let cause = errors.iter().find(|error| match inverse_ambiguity(error) {
                    None => true,
                    Some((binding, ambiguous)) => {
                        !hard_failure
                            && binding == key
                            && ambiguous
                                .iter()
                                .filter(|candidate| {
                                    *candidate == key || !failures.contains_key(*candidate)
                                })
                                .count()
                                >= 2
                    }
                });
                if let Some(cause) = cause {
                    rejected_now.insert(key.clone(), cause.clone());
                }
            }
            // Mutually ambiguous selections have no unique provider.
            if rejected_now.is_empty() {
                rejected_now.extend(failures.into_iter().map(|(key, errors)| {
                    (
                        key,
                        errors
                            .into_iter()
                            .next()
                            .expect("at least one lookup failure"),
                    )
                }));
            }
            for (key, error) in rejected_now {
                candidates.remove(&key);
                rejected.insert(key, error);
            }
        };
        for (key, column_error) in column_failures {
            let available = |key: &str| {
                if declarations.contains_key(key) {
                    Ok(candidates.contains(key))
                } else {
                    store.physical_is_declared(key)
                }
            };
            let error =
                match store.physical_validate_decoder(&key, &declarations[&key].2, available) {
                    Ok(check) => check.ambiguities.into_iter().next().unwrap_or(column_error),
                    Err(error) if error.invalidates_command() => return Err(error),
                    Err(error) => error,
                };
            rejected.insert(key, error);
        }
        for (key, (name, mut root, recovery)) in declarations {
            let binding = CellNameKey::Project(ProjectName::Binding(key.clone()));
            let diagnostic = CellNameKey::Diagnostic {
                module: root.metadata.owner().to_owned(),
                name: format!("binding_from:{key}"),
            };
            let selected = dependencies.get(&key).into_iter().flatten();
            save_recovery_dependencies(store, &name, &mut root, &recovery, selected)?;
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
                                kind: crate::storage::bindings::BindingKind::Recovery,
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
                if !store.physical_is_published(&key)? {
                    // A forwarded failure of an earlier table yields to the contract.
                    store.cell_delete_name(&binding)?;
                    self.physical_publish(
                        &key,
                        recovery.target.cell(store)?,
                        Contract::Recovery(recovery),
                        root.metadata.owner_origin(),
                        None,
                    )?;
                }
            }
        }
        Ok(())
    }
}

/// The properties `from` promises (semantics §5.4): every declared base
/// property visible in the target view; for a fact-valued target (an image
/// or a grouping) its key projections and the visible fields a selected
/// table stores directly.
fn promised_fields(
    store: &crate::storage::Store,
    target: &CellId,
    visible: &[(String, CellId)],
    bindings: &BTreeMap<String, String>,
) -> Result<Vec<(String, CellId)>> {
    use crate::recoverability::{term, Term};
    let mut fetch = |id: &CellId| {
        Ok((
            store
                .cell_formula(id)?
                .ok_or("missing promised field formula")?,
            store.cell_result_required(id)?,
        ))
    };
    let crate::semantic_plan::values::StaticType::Set(dtype) =
        store.cell_result_required(target)?.r#type
    else {
        return Err("from target must be a dimension".into());
    };
    let mut stored = Vec::new();
    for binding in bindings.values() {
        let Some(Contract::Representation(table)) = store
            .physical_binding(binding)?
            .map(|binding| binding.contract)
        else {
            continue;
        };
        for (_, column) in columns(store, &table.selection.cell(store)?)? {
            stored.push(term(&column, &mut fetch)?);
        }
    }
    // A derived set (an image, a grouping, a summary) promises the visible
    // fields stored directly; a set of declared bases only its base
    // properties (computed metrics are computed from them).
    let projections =
        crate::storage::bindings::row_key::fact_projections(&dtype, visible, &mut fetch)?;
    let derived = projections.is_some() || crate::recoverability::bases(&dtype)?.is_none();
    let mut promised = Vec::new();
    for (index, (name, cell)) in visible.iter().enumerate() {
        let projection = projections
            .iter()
            .flatten()
            .any(|(projection, _)| *projection == index);
        let requested = term(cell, &mut fetch)?;
        let declared = match &requested {
            Term::Leaf(leaf) => matches!(
                store.cell_formula(leaf)?.map(|formula| formula.operation),
                Some(Operation::SourceField { .. })
            ),
            _ => false,
        };
        let kept = match &projections {
            Some(_) => projection || stored.contains(&requested),
            None => declared || derived && stored.contains(&requested),
        };
        if kept {
            promised.push((name.clone(), *cell));
        }
    }
    Ok(promised)
}

/// The identity of the recovered fact (semantics §5.4): any promised total
/// injective metric; each one determines the same fact. The fact of an
/// image or a by-key result is the value of its key: the tuple of the
/// target projections identifies it.
fn recovery_identity(
    store: &crate::storage::Store,
    target: &CellId,
    fields: &[(String, CellId)],
) -> Result<(String, Vec<crate::storage::bindings::FactProjection>)> {
    if let crate::semantic_plan::values::StaticType::Set(dtype) =
        store.cell_result_required(target)?.r#type
    {
        // A set with exactly one fact (a Unit summary): the fact is the unit
        // itself and needs no identifying metric (semantics §5.4).
        let unit =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Unit);
        if !dtype.is_empty()? && dtype.subtype(&unit)? {
            return Ok((String::new(), vec![]));
        }
        let mut fetch = |id: &CellId| {
            Ok((
                store
                    .cell_formula(id)?
                    .ok_or("missing target field formula")?,
                store.cell_result_required(id)?,
            ))
        };
        if let Some(projections) =
            crate::storage::bindings::row_key::fact_projections(&dtype, fields, &mut fetch)?
        {
            let projections = projections
                .into_iter()
                .map(|(index, path)| crate::storage::bindings::FactProjection {
                    field: fields[index].0.clone(),
                    path,
                })
                .collect();
            return Ok((String::new(), projections));
        }
    }
    // Any of them determines the same fact; the canonical one is the
    // earliest declared, so every recovery of the set agrees on it and no
    // name order decides it.
    let mut best: Option<((u8, String, u32), &String)> = None;
    for (name, cell) in fields {
        if store.invertibility(cell)?.is_none() {
            continue;
        }
        let rank = declaration_rank(store, cell)?;
        if best.as_ref().is_none_or(|(known, _)| rank < *known) {
            best = Some((rank, name));
        }
    }
    if let Some((_, name)) = best {
        return Ok((name.clone(), vec![]));
    }
    let target = match store.cell_result_required(target)?.r#type {
        crate::semantic_plan::values::StaticType::Set(dtype) => dtype.presentation()?,
        _ => return Err("from target must be a dimension".into()),
    };
    Err(format!(
        "{target}: from не восстанавливает идентичность: среди обещанных свойств нет тотальной инъективной метрики; объявите её с inverse = true"
    )
    .into())
}

/// The first promised property that another `from` of the same set also
/// promises.
fn ambiguous_recovery(
    store: &crate::storage::Store,
    key: &str,
    recovery: &Recovery,
    others: &[(String, Recovery)],
) -> Result<Option<CoreError>> {
    let Some(domain) = store.cell_dimension_domain(&recovery.target.cell(store)?)? else {
        return Ok(None);
    };
    let fields = recovery
        .fields
        .iter()
        .map(|field| &field.field)
        .collect::<BTreeSet<_>>();
    for (other_key, other) in others {
        if other_key == key {
            continue;
        }
        let Some(other_domain) = store.cell_dimension_domain(&other.target.cell(store)?)? else {
            continue;
        };
        if !domain.equivalent(&other_domain)? {
            continue;
        }
        if let Some(field) = other
            .fields
            .iter()
            .find(|field| fields.contains(&field.field))
        {
            return Ok(Some(
                format!(
                    "{}: несколько from восстанавливают это свойство; оставьте один from для множества",
                    field.subject
                )
                .into(),
            ));
        }
    }
    Ok(None)
}

/// A recovery after its tables were resolved again.
enum Refresh {
    Ready(CellName, Recovery),
    /// A named table failed: (target, failed table). The table reports its
    /// own cause; readers of the target get it without a second diagnostic.
    Failed(CellId, CellId),
}

/// Every implementation slot name of a derived recovery.
fn recovery_slots(recovery: &Recovery, key: &str) -> Vec<BindingCell> {
    fn add(recovery: &Recovery, out: &mut Vec<BindingCell>) {
        out.extend([
            recovery.target.clone(),
            recovery.target_selection.clone(),
            recovery.decoded.clone(),
        ]);
        out.extend(
            recovery
                .fields
                .iter()
                .filter_map(|field| field.cell.clone()),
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
fn recovery_formula(
    store: &crate::storage::Store,
    key: &str,
    declaration: Recovery,
    slots: Vec<(BindingCell, CellId)>,
    origin: &NameOwner,
) -> Result<(Operation, Vec<CellInput>)> {
    let mut inputs = Vec::new();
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
    Ok((
        Operation::ImplementationRecovery {
            binding: key.into(),
            recovery: Box::new(declaration),
        },
        inputs,
    ))
}

/// The declaration site of the property under a promised field: declared
/// properties in declaration order first, derived metrics after them.
fn declaration_rank(store: &crate::storage::Store, cell: &CellId) -> Result<(u8, String, u32)> {
    let mut fetch = |id: &CellId| {
        Ok((
            store
                .cell_formula(id)?
                .ok_or("missing promised field formula")?,
            store.cell_result_required(id)?,
        ))
    };
    if let crate::recoverability::Term::Leaf(leaf) = crate::recoverability::term(cell, &mut fetch)?
    {
        if let Some(Operation::SourceField { key, .. }) =
            store.cell_formula(&leaf)?.map(|formula| formula.operation)
        {
            let name = CellNameKey::metric(key.namespace.as_str(), key.name.clone(), key.domain);
            if let Some(location) = store
                .cell_get_name(&name)?
                .and_then(|binding| binding.metadata.definition().cloned())
            {
                return Ok((0, location.path, location.line as u32));
            }
        }
    }
    Ok((1, String::new(), 0))
}

fn save_recovery_dependencies<'a>(
    store: &crate::storage::Store,
    name: &CellNameKey,
    root: &mut CellName,
    recovery: &Recovery,
    selected: impl Iterator<Item = &'a String>,
) -> Result<()> {
    let mut formula = store
        .cell_formula(&root.cell)?
        .ok_or("missing recovery dependency formula")?;
    formula.inputs.retain(|input| match input {
        CellInput::Name(CellNameKey::Project(ProjectName::Binding(key))) => {
            recovery.sources.values().any(|source| source == key)
        }
        _ => true,
    });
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
