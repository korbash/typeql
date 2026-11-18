//! Lua records become typed physical contracts, separately from logical cells.
use super::*;
use crate::storage::{bindings::*, CellInput};
fn binding_key(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::storage::canonical_key(value)?)
    ))
}
impl Graph {
    fn physical_source_key(&self, reference: &Value) -> Result<String> {
        let id = integer(&self.resolve(reference)?)?;
        let spec = crate::context::with(|c| c.store.read_definition(id))?;
        if spec["kind"] == "Error" { return Err(text(&spec["message"])?.into()); }
        if spec["kind"] != "PhysicalSource" {
            return Err(
                format!("from source must be an explicitly selected materialized handle or finite catalog (found {})",spec["kind"].as_str().unwrap_or("missing")).into(),
            );
        }
        Ok(text(&spec["key"])?.into())
    }
    fn physical_scope(&self, value: &Value) -> Result<Value> {
        let mut scope = value.clone();
        if let Some(source) = value.get("source") {
            scope["namespace"] = json!(format!(
                "@project/source-columns/{}",
                self.physical_source_key(source)?
            ));
        }
        Ok(scope)
    }
    fn physical_selection(
        &self,
        domain: &CellId,
        scope: &Value,
    ) -> Result<(CellId, crate::scope::FileScope)> {
        let scope = self.physical_scope(scope)?;
        let record = json!({"scope":scope});
        let (scope_cell, context) = self.file_scope_value(&record)?;
        let file_scope = Self::selection_scope_key(&record);
        let formula = CellFormula {
            operation: "lookup-read".into(),
            inputs: vec![
                CellInput::Cell(domain.clone()),
                CellInput::Cell(scope_cell),
                CellInput::Name(file_scope.clone()),
            ],
            literals: json!({"lookup":{"method":"interface","qualified":record["scope"]["namespace"].is_string(),"file_scope":file_scope}}),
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
        for name in selected.response["value"]["names"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if selected.response["value"]["entries"][name]["best"]
                .as_array()
                .is_some_and(|v| v.len() > 1)
            {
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
    pub(super) fn binding_source(&mut self, record: &Value) -> Result<()> {
        self.saved_cell_wave()?;
        let domain = self.construction_input(&record["domain"])?;
        let (selection, scope) = self.physical_selection(&domain, &record["scope"])?;
        let database = text(&record["storage"]["database"])?;
        let table = text(&record["storage"]["table"])?;
        if database.is_empty() || table.is_empty() {
            return Err("materialized_as requires nonempty database and table".into());
        }
        let owner = crate::context::with(|c| {
            c.store
                .saved_name_context()
                .map(|v| v.0)
                .unwrap_or_default()
        });
        let key = binding_key(&("representation", owner, &domain, &scope, database, table))?;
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
                    database: database.into(),
                    table: table.into(),
                },
            }),
        )?;
        self.binding_read_columns(&key)?;
        let project = self.projects.get("").map(|p| p.facade).unwrap_or(0);
        let facade = handle("physical-source-handle", &key)?;
        definition(
            facade,
            json!({"kind":"PhysicalSource","key":key,"project":project}),
        )?;
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        Ok(())
    }
    pub(super) fn binding_catalog(&mut self, record: &Value) -> Result<()> {
        let domain = self.construction_input(&record["domain"])?;
        let (selection, scope) = self.physical_selection(&domain, &record["scope"])?;
        let members = crate::context::with(|c| columns(&c.store, &selection))?;
        let rows = record["rows"].as_array().ok_or("catalog requires an explicit rows list")?;
        let semantics = self.semantics()?;
        let mut types = BTreeMap::new();
        for (name, cell) in members {
            let result = crate::context::with(|c| c.store.cell_result_required(&cell))?;
            let crate::semantic_plan::values::StaticType::Metric(dtype) = result.r#type else {
                return Err("catalog columns must be metrics".into());
            };
            types.insert(name, dtype.result);
        }
        let mut values = Vec::new();
        for row in rows {
            let row = row.as_object().ok_or("catalog rows must contain column records")?;
            for (name, value) in row {
                if !types.contains_key(name) {
                    return Err(format!("catalog column {name} is absent from the selected schema view").into());
                }
                if !value.is_null() && !value.is_string() && !value.is_boolean() && !value.is_number() {
                    return Err("catalog values must be scalar literals".into());
                }
            }
            for (name, dtype) in &types {
                let value = row.get(name).unwrap_or(&Value::Null);
                let accepts = crate::context::with_sets(|engine| {
                    let dtype = dtype.restore(engine)?;
                    crate::membership::accepts(engine, &dtype, value, &semantics)
                })?;
                if !accepts {
                    return Err(format!("catalog value does not belong to column {name}").into());
                }
            }
            values.push(row.iter().map(|(name,value)| Ok((name.clone(),PhysicalLiteral::from_json(value)?))).collect::<Result<BTreeMap<_,_>>>()?);
        }
        let owner = crate::context::with(|c| c.store.saved_name_context().map(|v| v.0).unwrap_or_default());
        // Row literals are physical data. They never participate in cell identity.
        let key = binding_key(&("catalog", owner, &domain, &scope, &record["label"]))?;
        let (domain_ref, selection_ref) = crate::context::with(|c| {
            Ok::<_, CoreError>((
                c.store.physical_input(&key, "domain", domain.clone())?,
                c.store.physical_input(&key, "selection", selection)?,
            ))
        })?;
        self.physical_publish(&key, &domain, Contract::Representation(Representation {
            domain: domain_ref, selection: selection_ref, scope, storage: Storage::Finite { rows: values },
        }))?;
        self.binding_read_columns(&key)?;
        let facade = handle("physical-source-handle", &key)?;
        let project = self.projects.get("").map(|p| p.facade).unwrap_or(0);
        definition(facade, json!({"kind":"PhysicalSource","key":key,"project":project}))?;
        self.values.insert(text(&record["ref"])?.into(), json!(facade));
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
    pub(super) fn binding_read(&mut self, record: &Value) -> Result<()> {
        let key = self.physical_source_key(&record["source"])?;
        let binding = crate::context::with(|c| c.store.physical_binding(&key))?
            .ok_or("selected physical source no longer exists")?;
        let Contract::Representation(source) = binding.contract else {
            return Err("from read requires a representation handle".into());
        };
        let cell = complete_record(
            record,
            CellFormula {
                operation: "implementation-read".into(),
                inputs: vec![CellInput::Cell(crate::context::with(|c| {
                    source.domain.cell(&c.store)
                })?)],
                literals: json!({"binding":key}),
            },
        )?;
        let facade = self.cell_view(&cell, None)?;
        self.cells.insert(facade, cell);
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        self.projections
            .insert(facade, text(&record["ref"])?.into());
        Ok(())
    }
    pub(super) fn binding_from(&mut self, record: &Value) -> Result<()> {
        let target = self.construction_input(&record["target"])?;
        let decoded = self.construction_input(&record["decoded"])?;
        if !record["target_scope"]["namespace"].is_string() {
            return Err("from requires an explicit target namespace/view".into());
        }
        let (target_selection, target_view) =
            self.physical_selection(&target, &record["target_scope"])?;
        let (decoded_selection, decoded_view) =
            self.physical_selection(&decoded, &record["decoded_scope"])?;
        let sources = record["sources"]
            .as_array()
            .ok_or("from requires explicitly selected sources")?
            .iter()
            .map(|source| {
                Ok((
                    text(&source["name"])?.into(),
                    self.physical_source_key(&source["value"])?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        if sources.is_empty() {
            return Err("from requires at least one explicitly selected source".into());
        }
        let identity = text(&record["identity"])?.to_owned();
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
        self.physical_publish(&key, &target, Contract::Recovery(recovery))?;
        self.values.insert(
            text(&record["ref"])?.into(),
            self.resolve(&record["target"])?,
        );
        Ok(())
    }
}
pub(crate) fn compile(request: &Value) -> Result<Value> {
    let context = crate::context::current();
    let (cell, scope) = {
        let mut graph = context.module_graph.borrow_mut();
        graph.flush()?;
        (
            graph.construction_input(&request["value"])?,
            graph.physical_scope(&request["scope"])?,
        )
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
