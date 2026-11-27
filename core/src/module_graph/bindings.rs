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
                    rows: declaration_syntax::catalog_rows(options, |scalar| {
                        let dtype = scalar
                            .dtype
                            .as_ref()
                            .filter(|_| !scalar.unit && scalar.duration_unit.is_none())
                            .ok_or("catalog values must be scalar literals")?;
                        let cell = self.syntax_cell(dtype.clone())?;
                        let value = crate::context::with(|context| {
                            context.store.cell_result_required(&cell)
                        })?;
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
        let mut row_inverse = Vec::new();
        for argument in &table.row_inverse {
            let cell = self.scalar_argument(argument)?;
            if self.error_message(&cell)?.is_some() {
                return Ok(Err(cell));
            }
            row_inverse.push(cell);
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
                    .iter()
                    .enumerate()
                    .map(|(index, cell)| {
                        c.store.physical_input(
                            &key,
                            &format!("row_inverse:{index}"),
                            *cell,
                            origin.clone(),
                        )
                    })
                    .collect::<Result<_>>()?,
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
        // The literals are known statically: a repeated value of a metric
        // declared `inverse = true` is an error (reverse-sources.md
        // «Конечный каталог»).
        let mut fetch = |id: &CellId| {
            crate::context::with(|c| {
                Ok((
                    c.store
                        .cell_formula(id)?
                        .ok_or("missing catalog column formula")?,
                    c.store.cell_result_required(id)?,
                ))
            })
        };
        for (name, cell) in &members {
            let crate::recoverability::Term::Leaf(leaf) =
                crate::recoverability::term(cell, &mut fetch)?
            else {
                continue;
            };
            let declared = crate::context::with(|c| {
                Ok::<_, CoreError>(
                    matches!(
                        c.store
                            .cell_formula(&leaf)?
                            .map(|formula| formula.operation),
                        Some(Operation::SourceField { .. })
                    ) && c.store.invertibility(&leaf)?.is_some(),
                )
            })?;
            if !declared {
                continue;
            }
            let mut seen: Vec<&crate::datum::Datum> = Vec::new();
            for row in rows {
                let Some(value) = row.get(name).filter(|value| !value.is_null()) else {
                    continue;
                };
                if seen.contains(&value) {
                    let metric =
                        crate::context::with(|c| super::derivation::metric_name(&c.store, &leaf))?;
                    return Err(format!(
                        "значение {value} колонки {name} повторяется в записях каталога, а {metric} объявлена inverse = true"
                    )
                    .into());
                }
                seen.push(value);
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
            (BindingCell::named(&key, "population"), target),
            (BindingCell::named(&key, "visible"), visible),
        ];
        let declaration = Recovery {
            target: slots[0].0.clone(),
            target_selection: slots[1].0.clone(),
            target_view,
            identity: String::new(),
            fact_value: vec![],
            population: slots[2].0.clone(),
            sources: bindings,
            fields: vec![],
            tables: objects,
            lookups: vec![],
            joins: vec![],
            parts: vec![],
            discriminator: None,
            inner_join: false,
            property_sources: BTreeMap::new(),
        };
        let name = declaration.name(&key);
        // The same `from` again in one module: a set has one `from`.
        if let Err(error) = store.cell_check_export(&name, None) {
            if error.invalidates_command() {
                return Err(error);
            }
            return Err(second_from_error(store, &target)?.into());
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
                let binding = CellNameKey::Project(ProjectName::Binding(key.clone()));
                // Reclaim this unchanged publication, or its rejection, from
                // the retiring module.
                for reclaimed in [binding, diagnostic] {
                    if let Some(candidate) = store.cell_stored_name(&reclaimed)? {
                        store.cell_put_name(&reclaimed, &candidate)?;
                    }
                }
                store.retain_recovery_population(&key, &target)?;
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
    ) -> Result<std::result::Result<(Recovery, Vec<(BindingCell, CellId)>), CellId>> {
        let store = &crate::context::current().store;
        let fields = view_columns(store, &visible)?;
        let mut promised = promised_fields(store, &target, &fields, &bindings)?;
        // The fact of a union of bases has no injective metric of its own: it
        // is recovered as a reference to one of the bases through the branch
        // keys the table stores (rules 4 and 6).
        if union_of_bases(store, &target)? {
            let mut injective = false;
            for (_, cell) in &promised {
                injective |= store.invertibility(cell)?.is_some();
            }
            if !injective {
                promised.push((FACT.into(), target));
            }
        }
        let (identity, fact_value) = recovery_identity(store, &target, &promised)?;
        let identifying = identity_fields(&identity, &fact_value);
        let derived = self.derive_recovery(&target, &promised, &identifying, &bindings)?;
        let selection = |held: &[(FieldDerivation, CellId)]| {
            let held = promised
                .iter()
                .filter(|(name, _)| held.iter().any(|(field, _)| field.field == *name))
                .collect::<Vec<_>>();
            complete(CellFormula {
                operation: Operation::Composition(
                    held.iter().map(|(name, _)| name.clone()).collect(),
                ),
                inputs: held
                    .iter()
                    .map(|(_, cell)| CellInput::Cell(*cell))
                    .collect(),
            })
        };
        let mut slots = vec![
            (BindingCell::named(key, "target"), target),
            (
                BindingCell::named(key, "target_selection"),
                selection(&derived.fields)?,
            ),
            (BindingCell::named(key, "population"), derived.population),
            (BindingCell::named(key, "visible"), visible),
        ];
        let parts = recovery_parts(&derived.parts, &mut slots, |index| {
            BindingCell::named(key, &format!("part:{index}"))
        });
        let mut lookups = Lookups::default();
        // Every promised property, in view order, wherever it is read.
        let mut derivations = Vec::new();
        for (name, _) in &promised {
            let Some((field, implementation)) =
                derived.all_fields().find(|(field, _)| field.field == *name)
            else {
                continue;
            };
            let mut field = field.clone();
            let slot = BindingCell::named(key, &format!("field:{}", field.field));
            field.cell = Some(slot.clone());
            slots.push((slot, *implementation));
            self.lookups_of(key, "", &field.subject, *implementation, &mut lookups)?;
            derivations.push(field);
        }
        let mut joins = Vec::new();
        let mut property_sources = BTreeMap::new();
        for (index, join) in derived.joins.iter().enumerate() {
            let slot = |name: &str| BindingCell::named(key, &format!("join:{index}:{name}"));
            slots.push((slot("target"), target));
            slots.push((slot("target_selection"), selection(&join.fields)?));
            slots.push((slot("population"), join.population));
            let mut fields = Vec::new();
            for (field, implementation) in &join.fields {
                if !identifying.contains(&field.field) {
                    let (_, metric) = promised
                        .iter()
                        .find(|(name, _)| *name == field.field)
                        .expect("join recovers a promised property");
                    property_sources.insert(store.physical_declared_metric(metric)?, index);
                }
                let mut field = field.clone();
                let cell = slot(&format!("field:{}", field.field));
                field.cell = Some(cell.clone());
                slots.push((cell, *implementation));
                fields.push(field);
            }
            joins.push(Recovery {
                target: slot("target"),
                target_selection: slot("target_selection"),
                target_view: target_view.clone(),
                identity: identity.clone(),
                fact_value: fact_value.clone(),
                population: slot("population"),
                parts: vec![],
                discriminator: None,
                inner_join: join.inner,
                property_sources: BTreeMap::new(),
                sources: BTreeMap::from([(join.source.clone(), join.binding.clone())]),
                fields,
                tables: vec![],
                lookups: vec![],
                joins: vec![],
            });
        }
        if let Some(failed) = lookups.failed {
            return Ok(Err(failed));
        }
        if !lookups.errors.is_empty() {
            return Err(lookups.errors.join("\n").into());
        }
        slots.extend(lookups.slots);
        let lookups = lookups
            .found
            .into_iter()
            .map(|(_, lookup)| lookup)
            .collect::<Vec<_>>();
        for join in &mut joins {
            join.lookups = lookups.clone();
        }
        let declaration = Recovery {
            target: slots[0].0.clone(),
            target_selection: slots[1].0.clone(),
            target_view,
            identity,
            fact_value,
            population: slots[2].0.clone(),
            sources: bindings,
            fields: derivations,
            tables: vec![],
            lookups,
            joins,
            parts,
            discriminator: derived.discriminator,
            inner_join: false,
            property_sources,
        };
        Ok(Ok((declaration, slots)))
    }

    /// Rule 4: the inverse keys an implementation reads, each recovered
    /// through the `from` of its set.
    fn lookups_of(
        &self,
        key: &str,
        prefix: &str,
        subject: &str,
        implementation: CellId,
        lookups: &mut Lookups,
    ) -> Result<()> {
        let store = &crate::context::current().store;
        for function in store.inverse_functions(&implementation)? {
            if lookups.found.iter().any(|(known, _)| *known == function) {
                continue;
            }
            let slot = format!("{prefix}lookup:{}", lookups.found.len());
            match self.key_lookup(key, &slot, subject, function, lookups)? {
                Ok(lookup) => lookups.found.push((function, lookup)),
                Err(error) => {
                    if !lookups.errors.contains(&error) {
                        lookups.errors.push(error);
                    }
                }
            }
        }
        Ok(())
    }

    /// Rule 4 (semantics §5.4.1): the inverse key `function` is recovered
    /// through the `from` of the referenced set (reverse-sources.md
    /// «Восстановление»): the found fact's identity and the key, read from
    /// the tables of that `from`. Keys recovered through further references
    /// follow their own sets; a key needed again on its own chain is a cycle.
    fn key_lookup(
        &self,
        key: &str,
        slot: &str,
        subject: &str,
        function: CellId,
        outer: &mut Lookups,
    ) -> Result<std::result::Result<KeyLookup, String>> {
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
        let set = match &value.r#type {
            crate::semantic_plan::values::StaticType::Metric(dtype) => {
                dtype.domain.presentation()?
            }
            _ => return Err("inverse lookup requires a metric".into()),
        };
        let metric = store.physical_declared_metric(&function)?;
        let name = super::derivation::metric_name(store, &metric)?;
        let field = match store
            .cell_formula(&metric)?
            .map(|formula| formula.operation)
        {
            Some(Operation::SourceField { key, .. }) => key.name,
            _ => "key".into(),
        };
        let missing = format!("{subject}: from у {set} не восстанавливает {name}");
        // The `from` of the referenced set; for a subset without its own,
        // the narrowest `from` covering it (the key checks the subset).
        let mut equivalent = Vec::new();
        let mut covering = Vec::new();
        let mut failed = None;
        for (declaration, entry) in store.all_recovery_names()? {
            let CellNameKey::Project(ProjectName::Recovery { binding, .. }) = &declaration else {
                continue;
            };
            if store.cell_declaration_retiring(entry.metadata.owner(), &declaration) {
                continue;
            }
            let recovery = store.recovery_recipe(&entry.cell)?;
            let Ok(other) = recovery.target.cell(store) else {
                continue;
            };
            let Some(candidate) = store.cell_dimension_domain(&other)? else {
                continue;
            };
            // A `from` over a failed table forwards that table's cause; it
            // is not a second `from` of its set.
            match self.table_bindings(&recovery.tables) {
                Ok(Err(failure)) => {
                    if domain.equivalent(&candidate)? || candidate.covers(&domain)? {
                        failed.get_or_insert(failure);
                    }
                    continue;
                }
                Err(error) if error.invalidates_command() => return Err(error),
                _ => {}
            }
            let found = (declaration.clone(), binding.clone(), recovery, other);
            if domain.equivalent(&candidate)? {
                equivalent.push(found);
            } else if candidate.covers(&domain)? {
                covering.push((found, candidate));
            }
        }
        if equivalent.is_empty() {
            let mut narrowest = Vec::new();
            for (index, (_, candidate)) in covering.iter().enumerate() {
                let mut wider = false;
                for (other, (_, known)) in covering.iter().enumerate() {
                    if other != index && candidate.covers(known)? && !known.covers(candidate)? {
                        wider = true;
                    }
                }
                if !wider {
                    narrowest.push(index);
                }
            }
            equivalent = covering
                .into_iter()
                .enumerate()
                .filter(|(index, _)| narrowest.contains(index))
                .map(|(_, (found, _))| found)
                .collect();
        }
        let (declaration, binding, recovery, other) = match equivalent.len() {
            0 if failed.is_some() => {
                outer.failed = failed;
                return Ok(Err(missing));
            }
            0 => return Ok(Err(format!("{subject}: у {set} нет from"))),
            1 => equivalent.pop().expect("one from"),
            _ => return Ok(Err(format!("{subject}: у {set} несколько from"))),
        };
        if outer
            .chain
            .iter()
            .any(|(known, cell, _)| *known == binding && *cell == metric)
        {
            let start = outer
                .chain
                .iter()
                .position(|(known, cell, _)| *known == binding && *cell == metric)
                .expect("a link of the chain");
            let mut links = outer.chain[start..]
                .iter()
                .map(|(_, _, name)| name.clone())
                .collect::<Vec<_>>();
            links.push(name);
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
        let Some(visible) = store.cell_get_name(&BindingCell::named(&binding, "visible").0)? else {
            return Ok(Err(missing));
        };
        let visible = view_columns(store, &visible.cell)?;
        let promised = promised_fields(store, &other, &visible, &tables)?;
        let mut promises_key = false;
        for (_, cell) in &promised {
            promises_key |= matches!(
                crate::recoverability::term(cell, &mut fetch)?,
                crate::recoverability::Term::Leaf(leaf) if leaf == metric
            );
        }
        if !promises_key {
            return Ok(Err(missing));
        }
        let Ok((identity, _)) = recovery_identity(store, &other, &promised) else {
            return Ok(Err(missing));
        };
        let Some((_, identity_cell)) = promised.iter().find(|(name, _)| *name == identity) else {
            return Ok(Err(missing));
        };
        let identity_cell = match crate::recoverability::term(identity_cell, &mut fetch)? {
            crate::recoverability::Term::Leaf(leaf) => leaf,
            _ => *identity_cell,
        };
        let mut fields = vec![(identity.clone(), identity_cell)];
        if identity_cell != metric {
            fields.push((field, metric));
        }
        let derived = match self.derive_recovery(&other, &fields, &[identity.clone()], &tables) {
            Ok(derived) => derived,
            Err(error) if error.invalidates_command() => return Err(error),
            Err(_) => return Ok(Err(missing)),
        };
        // The key may be stored by a table joined by identity.
        let parts = derived.parts;
        let discriminator = derived.discriminator;
        let (population, derived) = match derived
            .joins
            .into_iter()
            .find(|join| join.fields.iter().any(|(field, _)| field.field != identity))
        {
            Some(join) => (join.population, join.fields),
            None => (derived.population, derived.fields),
        };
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
        let mut nested = Lookups {
            chain: outer.chain.clone(),
            ..Default::default()
        };
        nested.chain.push((binding.clone(), metric, name.clone()));
        let mut slots = vec![
            (slot_name("target"), other),
            (slot_name("target_selection"), target_selection),
            (slot_name("population"), population),
        ];
        let parts = recovery_parts(&parts, &mut slots, |index| {
            slot_name(&format!("part:{index}"))
        });
        let mut derivations = Vec::new();
        for (mut derivation, implementation) in derived {
            let field_slot = slot_name(&format!("field:{}", derivation.field));
            derivation.cell = Some(field_slot.clone());
            slots.push((field_slot, implementation));
            self.lookups_of(
                key,
                &format!("{slot}:"),
                subject,
                implementation,
                &mut nested,
            )?;
            derivations.push(derivation);
        }
        if nested.failed.is_some() {
            outer.failed = nested.failed;
        }
        if let Some(error) = nested.errors.into_iter().next() {
            return Ok(Err(error));
        }
        slots.extend(nested.slots);
        outer.slots.extend(slots);
        Ok(Ok(KeyLookup {
            key: metric,
            table: set,
            recovery: Recovery {
                target: slot_name("target"),
                target_selection: slot_name("target_selection"),
                target_view: Default::default(),
                identity,
                fact_value: vec![],
                population: slot_name("population"),
                parts,
                discriminator,
                inner_join: false,
                property_sources: BTreeMap::new(),
                sources: tables,
                fields: derivations,
                tables: recovery.tables.clone(),
                lookups: nested.found.into_iter().map(|(_, lookup)| lookup).collect(),
                joins: vec![],
            },
            declaration: Some(declaration),
        }))
    }

    /// The named tables of a `from`, as they are published now: binding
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
        Ok(Ok(bindings))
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
        let bindings = match self.table_bindings(&recovery.tables)? {
            Ok(bindings) => bindings,
            Err(failed) => return Ok(Refresh::Failed(recovery.target.cell(store)?, failed)),
        };
        let (mut declaration, slots) = match self.recovery_contract(
            key,
            recovery.target.cell(store)?,
            visible.cell,
            recovery.target_view.clone(),
            bindings,
        )? {
            Ok(contract) => contract,
            Err(failed) => return Ok(Refresh::Failed(recovery.target.cell(store)?, failed)),
        };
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
            let name = CellNameKey::Project(ProjectName::Binding(key.clone()));
            c.store.cell_check_export(&name, None)?;
            let metadata = NameMetadata::new(
                origin,
                NameProvenance::PhysicalBinding {
                    kind: crate::storage::bindings::BindingKind::Recovery,
                    definition: site.location.clone(),
                },
            );
            c.store.cell_put_name(
                &name,
                &CellName {
                    source: None,
                    cell,
                    metadata: metadata.clone(),
                },
            )?;
            c.store
                .save_recovery_population(&key, &target, &metadata, true)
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
                // together: a changed one wakes the others of its set. A
                // rejected one may now find the `from` of a set it refers to.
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
                    if !store.physical_is_published(binding)? {
                        pending.insert(other.clone());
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
        for key in refresh_failures.keys() {
            candidates.remove(key);
        }
        for key in failed_tables.keys() {
            candidates.remove(key);
        }
        // A set has one `from`; several are an error, reported at each of
        // them, and none is chosen by order (reverse-sources.md
        // «Восстановление»). A failed one still counts.
        let mut others = Vec::new();
        for (key, binding) in
            store.published_bindings(crate::storage::bindings::BindingKind::Recovery)?
        {
            if let Contract::Recovery(recovery) = binding.contract {
                if !declarations.contains_key(&key) {
                    others.push((key, recovery.target.cell(store)?));
                }
            }
        }
        for (key, (_, _, recovery)) in &declarations {
            if !failed_tables.contains_key(key) {
                others.push((key.clone(), recovery.target.cell(store)?));
            }
        }
        let mut populations = BTreeMap::new();
        for (key, cell) in others {
            if let Some(domain) = store.cell_dimension_domain(&cell)? {
                populations.insert(key, (cell, domain));
            }
        }
        let mut roots = std::collections::HashMap::<_, Vec<_>>::new();
        let mut derived = Vec::new();
        for (key, (_, domain)) in &populations {
            if let Some(root) = domain.declared_root() {
                roots.entry(root).or_default().push((key, domain));
            } else {
                derived.push((key, domain));
            }
        }
        for key in declarations.keys() {
            let Some((target, domain)) = populations.get(key) else {
                continue;
            };
            let mut duplicate = false;
            if let Some(root) = domain.declared_root() {
                duplicate = roots[root].len() > 1;
                for (_, known) in &derived {
                    if duplicate || domain.equivalent(known)? {
                        duplicate = true;
                        break;
                    }
                }
            } else {
                for (other_key, (_, known)) in &populations {
                    if other_key != key && domain.equivalent(known)? {
                        duplicate = true;
                        break;
                    }
                }
            }
            if duplicate {
                candidates.remove(key);
                rejected.insert(key.clone(), second_from_error(store, target)?.into());
            }
        }
        // A second `from` and an independent failure of its properties are
        // both reported.
        for (key, error) in refresh_failures {
            match rejected.remove(&key) {
                Some(second) => {
                    rejected.insert(key, format!("{second}\n{error}").into());
                }
                None => {
                    rejected.insert(key, error);
                }
            }
        }
        // Reject invalid inputs and recovery formulas independently of lookup
        // selection, before they can make another recovery ambiguous.
        for (key, (_, _, recovery)) in &declarations {
            if !candidates.contains(key) {
                continue;
            }
            if let Err(error) = store.physical_validate_recovery_inputs(recovery) {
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
                match store.physical_validate_recovery(key, &declarations[key].2, available) {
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
                match store.physical_validate_recovery(&key, &declarations[&key].2, available) {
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
                store.save_recovery_population(&key, &target, &root.metadata, true)?;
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
                store.drop_recovery_population(&key, &recovery.target.cell(store)?)?;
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

fn recovery_parts(
    parts: &[super::derivation::DerivedPart],
    slots: &mut Vec<(BindingCell, CellId)>,
    mut slot: impl FnMut(usize) -> BindingCell,
) -> Vec<crate::storage::bindings::RecoveryPart> {
    parts
        .iter()
        .enumerate()
        .map(|(index, part)| {
            let population = slot(index);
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
    // A derived set (an image, a grouping, a summary) promises the visible
    // fields stored directly; a set of declared bases only its base
    // properties (computed metrics are computed from them).
    let projections =
        crate::storage::bindings::row_key::fact_projections(&dtype, visible, &mut fetch)?;
    let derived = projections.is_some() || crate::recoverability::bases(&dtype)?.is_none();
    let mut stored = Vec::new();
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
            }
        }
    }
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
    if let Some((name, _)) = fields.iter().find(|(_, cell)| cell == target) {
        return Ok((name.clone(), vec![]));
    }
    // Any of them determines the same fact. The canonical one depends only
    // on cells (architecture §3.10): the least cell of the property under
    // the field (a declared property, or the formula of a derived metric),
    // never the order or the place of declarations.
    let mut fetch = |id: &CellId| {
        Ok((
            store
                .cell_formula(id)?
                .ok_or("missing promised field formula")?,
            store.cell_result_required(id)?,
        ))
    };
    let mut best: Option<(CellId, &String)> = None;
    for (name, cell) in fields {
        if store.invertibility(cell)?.is_none() {
            continue;
        }
        let rank = match crate::recoverability::term(cell, &mut fetch)? {
            crate::recoverability::Term::Leaf(leaf) => leaf,
            _ => *cell,
        };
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

fn second_from_error(store: &crate::storage::Store, target: &CellId) -> Result<String> {
    let name = match store.cell_result_required(target)?.r#type {
        crate::semantic_plan::values::StaticType::Set(dtype) => dtype.presentation()?,
        _ => return Err("from target must be a dimension".into()),
    };
    Ok(format!(
        "{name}: у множества несколько from; перечислите все его таблицы в одном from"
    ))
}

/// The metrics of a target view a `from` can promise: a name selected
/// ambiguously, on several domains (each base of a union), is no property
/// of the target.
fn view_columns(store: &crate::storage::Store, visible: &CellId) -> Result<Vec<(String, CellId)>> {
    match store.cell_result_required(visible)?.value {
        crate::semantic_plan::values::Value::Composition { members, .. } => {
            let mut counts = BTreeMap::<String, usize>::new();
            for (name, _) in &members {
                *counts.entry(name.clone()).or_default() += 1;
            }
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
    let crate::semantic_plan::values::StaticType::Set(dtype) =
        store.cell_result_required(target)?.r#type
    else {
        return Ok(false);
    };
    Ok(crate::recoverability::bases(&dtype)?.is_some_and(|bases| bases.len() > 1))
}

/// Rule 4 lookups collected for one recovery.
#[derive(Default)]
struct Lookups {
    /// By inverse function.
    found: Vec<(CellId, KeyLookup)>,
    slots: Vec<(BindingCell, CellId)>,
    errors: Vec<String>,
    /// The keys being recovered, outermost first: (from binding, key, name).
    chain: Vec<(String, CellId, String)>,
    /// A failed table of a referenced `from`: its cause is forwarded.
    failed: Option<CellId>,
}

/// The identifying fields of a recovery: its identity, or the projections
/// of its fact value.
fn identity_fields(
    identity: &str,
    fact_value: &[crate::storage::bindings::FactProjection],
) -> Vec<String> {
    if identity.is_empty() {
        fact_value
            .iter()
            .map(|projection| projection.field.clone())
            .collect()
    } else {
        vec![identity.to_owned()]
    }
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
            recovery.population.clone(),
        ]);
        out.extend(recovery.parts.iter().map(|part| part.population.clone()));
        out.extend(
            recovery
                .fields
                .iter()
                .filter_map(|field| field.cell.clone()),
        );
        for lookup in &recovery.lookups {
            add(&lookup.recovery, out);
        }
        for join in &recovery.joins {
            add(join, out);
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
    // A reference follows the `from` of its set and the tables it names.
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
