//! Lua records become typed physical contracts, separately from logical cells.
use super::*;
use crate::lua_boundary::{DimensionInput, DisplayScope, ExpressionSite, NamedSource, PhysicalInput, TableBinding};
use crate::storage::{bindings::*, CellInput};
fn binding_key(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::storage::canonical_key(value)?)
    ))
}
impl Graph {
    pub(crate) fn physical_binding_key(&self, reference: crate::lua_boundary::PhysicalInput) -> Result<String> {
        match reference {
            PhysicalInput::Key { key } => Ok(key),
            PhysicalInput::Address(address) => match self.address_value(&address)? {
                AddressValue::Physical(key) => Ok(key.clone()),
                AddressValue::Handle(handle) | AddressValue::RawMetric(handle) => {
                    let view = crate::context::with(|c| c.store.read_definition(*handle))?;
                    Err(view["message"].as_str().unwrap_or("from source must be an explicitly selected materialized handle or finite catalog").into())
                }
                _ => Err("from source must be an explicitly selected materialized handle or finite catalog".into()),
            },
        }
    }
    fn physical_selection(
        &self,
        domain: &CellId,
        scope: &DisplayScope,
    ) -> Result<(CellId, crate::scope::FileScope)> {
        let (scope_cell, context) = self.file_scope_value_for(scope, None)?;
        let file_scope = Self::selection_scope_key_for(scope, None);
        let formula = CellFormula {
            operation: "lookup-read".into(),
            inputs: vec![
                CellInput::Cell(domain.clone()),
                CellInput::Cell(scope_cell),
                CellInput::Name(file_scope.clone()),
            ],
            literals: json!({"lookup":{"method":"interface","qualified":scope.namespace.is_some() || scope.source.is_some(),"file_scope":file_scope}}),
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
        if let Some(entries) = selected.response.value.entries() {
            if let Some((name, _)) = entries.iter().find(|(_, entry)| entry.best.len() > 1) {
                return Err(format!("ambiguous metric {name} in physical contract").into());
            }
        }
        Ok((complete(selected.formula)?, context))
    }
    fn physical_publish(&self, key: &str, domain: &CellId, contract: Contract) -> Result<()> {
        crate::context::with(|c| {
            c.store
                .cell_check_export(BINDING_NAMES, key, None, &Value::Null)?;
            let (owner, factory) = c.store.saved_name_context().unwrap_or_default();
            c.store.physical_put(
                key,
                &PhysicalBinding {
                    owner,
                    factory,
                    contract,
                },
            )?;
            c.store.cell_bind(
                BINDING_NAMES,
                key,
                &CellName {
                    source: None,
                    cell: domain.clone(),
                    metadata: json!({"kind":"physical-binding"}),
                },
            )
        })
    }
    pub(super) fn binding_source(&mut self, site: &ExpressionSite, input: DimensionInput, storage: TableBinding, scope: &DisplayScope) -> Result<()> {
        self.saved_cell_wave()?;
        let domain = self.declaration_operand(input, false)?;
        let (selection, scope) = self.physical_selection(&domain, scope)?;
        let TableBinding { database, table } = storage;
        if database.is_empty() || table.is_empty() {
            return Err("materialized_as requires nonempty database and table".into());
        }
        let owner = crate::context::with(|c| {
            c.store
                .saved_name_context()
                .map(|v| v.0)
                .unwrap_or_default()
        });
        let key = binding_key(&("representation", owner, &domain, &scope, &database, &table))?;
        let (domain_ref, selection_ref) = crate::context::with(|c| {
            Ok::<_, CoreError>((
                c.store.physical_input(&key, "domain", domain.clone())?,
                c.store.physical_input(&key, "selection", selection)?,
            ))
        })?;
        self.physical_publish(
            &key,
            &domain,
            Contract::Representation(Representation {
                domain: domain_ref,
                selection: selection_ref,
                scope,
                storage: Storage::Table {
                    database,
                    table,
                },
            }),
        )?;
        self.binding_read_columns(&key)?;
        self.values.insert(site.reference.clone(), AddressValue::Physical(key));
        Ok(())
    }
    pub(super) fn binding_catalog(&mut self, site: &ExpressionSite, input: DimensionInput, rows: Vec<BTreeMap<String, PhysicalLiteral>>, label: Option<String>, scope: &DisplayScope) -> Result<()> {
        let domain = self.declaration_operand(input, false)?;
        let (selection, scope) = self.physical_selection(&domain, scope)?;
        let members = crate::context::with(|c| columns(&c.store, &selection))?;
        let semantics = self.semantics()?;
        let mut types = BTreeMap::new();
        for (name, cell) in members {
            let result = crate::context::with(|c| c.store.cell_result_required(&cell))?;
            let crate::semantic_plan::values::StaticType::Metric(dtype) = result.r#type else {
                return Err("catalog columns must be metrics".into());
            };
            types.insert(name, dtype.result);
        }
        for row in &rows {
            for name in row.keys() {
                if !types.contains_key(name) {
                    return Err(format!("catalog column {name} is absent from the selected schema view").into());
                }
            }
            for (name, dtype) in &types {
                let value = row.get(name).map_or(Value::Null, PhysicalLiteral::json);
                let accepts = crate::sets::with_wire(|engine| {
                    let dtype = dtype.wire_key()?;
                    crate::membership::accepts(&engine.dtype(&dtype)?, &value, &crate::temporal::decode_builtins(engine, &semantics)?)
                })?;
                if !accepts {
                    return Err(format!("catalog value does not belong to column {name}").into());
                }
            }
        }
        let owner = crate::context::with(|c| c.store.saved_name_context().map(|v| v.0).unwrap_or_default());
        // Row literals are physical data. They never participate in cell identity.
        let key = binding_key(&("catalog", owner, &domain, &scope, &label))?;
        let (domain_ref, selection_ref) = crate::context::with(|c| {
            Ok::<_, CoreError>((
                c.store.physical_input(&key, "domain", domain.clone())?,
                c.store.physical_input(&key, "selection", selection)?,
            ))
        })?;
        self.physical_publish(&key, &domain, Contract::Representation(Representation {
            domain: domain_ref, selection: selection_ref, scope, storage: Storage::Finite { rows },
        }))?;
        self.binding_read_columns(&key)?;
        self.values.insert(site.reference.clone(), AddressValue::Physical(key));
        Ok(())
    }
    fn binding_read_columns(&self, key: &str) -> Result<()> {
        let binding = crate::context::with(|c| c.store.physical_binding(key))?
            .ok_or("physical source is missing")?;
        let Contract::Representation(source) = binding.contract else {
            return Err("physical read requires a representation".into());
        };
        let domain = crate::context::with(|c| source.domain.cell(&c.store))?;
        let cell = complete(CellFormula {
            operation: "implementation-read".into(),
            inputs: vec![CellInput::Cell(domain)],
            literals: json!({"binding":key}),
        })?;
        let columns =
            crate::context::with(|c| columns(&c.store, &source.selection.cell(&c.store)?))?;
        let namespace = format!("@project/source-columns/{key}");
        for (name, _) in columns {
            let field = complete(CellFormula {
                operation: "implementation-column".into(),
                inputs: vec![
                    CellInput::Cell(cell.clone()),
                    CellInput::Cell(crate::context::with(|c| source.selection.cell(&c.store))?),
                ],
                literals: json!({"column":name}),
            })?;
            let key = crate::storage::CellNameKey {
                domain: Some(cell.0.clone()),
                namespace: namespace.clone(),
                name,
            };
            crate::context::with(|c| {
                c.store.cell_bind(
                    &key.namespace,
                    &key.storage_name(),
                    &CellName {
                        source: None,
                        cell: field,
                        metadata: json!({"kind":"implementation-column"}),
                    },
                )
            })?;
        }
        Ok(())
    }
    pub(super) fn binding_read(&mut self, site: &ExpressionSite, input: PhysicalInput) -> Result<()> {
        let key = self.physical_binding_key(input)?;
        let binding = crate::context::with(|c| c.store.physical_binding(&key))?
            .ok_or("selected physical source no longer exists")?;
        let Contract::Representation(source) = binding.contract else {
            return Err("from read requires a representation handle".into());
        };
        self.complete_expression(site, "binding_read", CellFormula {
            operation: "implementation-read".into(),
            inputs: vec![CellInput::Cell(crate::context::with(|c| source.domain.cell(&c.store))?)],
            literals: json!({"binding":key}),
        })
    }
    pub(super) fn binding_from(
        &mut self, target: DimensionInput, target_scope: &DisplayScope, decoded: DimensionInput,
        decoded_scope: &DisplayScope, sources: Vec<NamedSource>, identity: String,
    ) -> Result<()> {
        let target = self.declaration_operand(target, false)?;
        let decoded = self.declaration_operand(decoded, false)?;
        if target_scope.namespace.is_none() {
            return Err("from requires an explicit target namespace/view".into());
        }
        let (target_selection, target_view) = self.physical_selection(&target, target_scope)?;
        let (decoded_selection, decoded_view) = self.physical_selection(&decoded, decoded_scope)?;
        let sources = sources.into_iter().map(|source| {
            Ok((source.name, self.physical_binding_key(source.value)?))
        }).collect::<Result<BTreeMap<_, _>>>()?;
        if sources.is_empty() {
            return Err("from requires at least one explicitly selected source".into());
        }
        let owner = crate::context::with(|c| {
            c.store
                .saved_name_context()
                .map(|v| v.0)
                .unwrap_or_default()
        });
        let key = binding_key(&("recovery", owner, &target, &target_view, &sources))?;
        let (target_ref, target_selection_ref, decoded_ref, decoded_selection_ref) =
            crate::context::with(|c| {
                Ok::<_, CoreError>((
                    c.store.physical_input(&key, "target", target.clone())?,
                    c.store
                        .physical_input(&key, "target_selection", target_selection)?,
                    c.store.physical_input(&key, "decoded", decoded)?,
                    c.store
                        .physical_input(&key, "decoded_selection", decoded_selection)?,
                ))
            })?;
        let recovery = Recovery {
            target: target_ref,
            target_selection: target_selection_ref,
            target_view,
            identity,
            decoded: decoded_ref,
            decoded_selection: decoded_selection_ref,
            decoded_view,
            sources,
            constraints: DeclaredConstraints {
                complete: true,
                unique: true,
                nonnull: true,
                identity_image: true,
            },
        };
        let mut pending = crate::context::with(|c| {
            Ok::<_, CoreError>(vec![
                recovery.decoded.cell(&c.store)?,
                recovery.decoded_selection.cell(&c.store)?,
            ])
        })?;
        let mut seen = std::collections::BTreeSet::new();
        while let Some(cell) = pending.pop() {
            if !seen.insert(cell.clone()) {
                continue;
            }
            let formula = crate::context::with(|c| c.store.cell_formula(&cell))?
                .ok_or("missing decoder formula")?;
            if formula.operation == "implementation-read" {
                let key = text(&formula.literals["binding"])?;
                if !recovery.sources.values().any(|source| source == key) {
                    return Err("decoder reads an unselected physical source".into());
                }
                continue;
            }
            if formula.operation == "implementation-column" {
                if let Some(CellInput::Cell(read)) = formula.inputs.first() {
                    pending.push(read.clone());
                }
                continue;
            }
            if matches!(
                formula.operation.as_str(),
                "source-field" | "identity-field" | "identity-representation"
            ) {
                return Err("decoder needs an explicitly selected physical read; logical properties are not physical inputs".into());
            }
            if matches!(formula.operation.as_str(), "dimension" | "set" | "scope") {
                continue;
            }
            pending.extend(formula.inputs.into_iter().filter_map(|input| {
                if let CellInput::Cell(cell) = input {
                    Some(cell)
                } else {
                    None
                }
            }));
        }
        self.saved_cell_wave()?;
        crate::context::with(|c| c.store.physical_validate(&recovery))?;
        self.physical_publish(&key, &target, Contract::Recovery(recovery))
    }
}
pub(crate) fn compile(request: crate::lua_boundary::CompileDimension) -> Result<Value> {
    let context = crate::context::current();
    let (cell, scope) = {
        let graph = context.module_graph.borrow();
        let cell = match graph.returned_reference(request.value)? {
            CellInput::Name(key) => context.store.cell_name(&key.namespace, &key.storage_name())?.ok_or("unknown dimension Name")?.cell,
            CellInput::Cell(cell) => cell,
        };
        let mut scope = request.scope;
        if let Some(source) = scope.source.clone() {
            scope.namespace = Some(format!("@project/source-columns/{}", graph.physical_binding_key(source)?));
        }
        (cell, scope)
    };
    let engine = crate::Engine(context.clone());
    if matches!(
        context.store.cell_result_required(&cell)?.r#type,
        crate::semantic_plan::values::StaticType::Metric(_)
    ) {
        return crate::sql::compile_graph(crate::semantic_plan::presentation::metric(
            &context.store,
            &cell,
        )?);
    }
    let display = crate::dimension_display::project(&context.store, &engine, &cell, &scope)?;
    crate::dimension_display::compile_projection(&context.store, display)
}
