//! Dimension definition cells and their native row projections.
use super::*;

impl Graph {
    pub(super) fn dimension(&mut self, record: &Value) -> Result<()> {
        let project = text(&record["project"])?;
        let token = text(&record["ref"])?;
        let namespace = crate::context::with(|c| {
            c.store
                .module_namespace(record["location"]["path"].as_str().unwrap_or(""))
        });
        let representation = self.resolve(&record["representation"])?;
        let view = record
            .get("view")
            .map(|value| self.resolve(value))
            .transpose()?;
        let parent = record.get("parent").map(|v| self.resolve(v)).transpose()?;
        let p = self
            .projects
            .get_mut(project)
            .ok_or("unknown declaration project")?;
        let proposed = if record["simple"] != false {
            p.display_sequence += 1;
            format!("{}_d{}", text(&record["name"])?, p.display_sequence)
        } else {
            text(&record["name"])?.into()
        };
        let name = text(&record["name"])?;
        let identity = (record["has_identity"] != false).then(|| {
            record["identity_name"]
                .as_str()
                .unwrap_or("__fact")
                .to_owned()
        });
        let representation = text(&representation)?.to_owned();
        let input = type_cell(&representation, &self.named_types)?;
        let representation_hash = crate::context::with(|c| c.store.cell_result(&input))?
            .ok_or(CoreError::Preparing)?
            .type_hash;
        let view_input = view
            .as_ref()
            .map(|value| type_cell(text(value)?, &self.named_types))
            .transpose()?;
        let parent_cell = parent
            .as_ref()
            .map(|v| -> Result<CellId> {
                let key = text(v)?;
                let cell = self
                    .named_types
                    .get(key)
                    .cloned()
                    .ok_or("dimension parent must belong to the same project")?;
                if record["has_identity"] == false
                    || storage(key)?["kind"] != storage(&representation)?["kind"]
                {
                    return Err("child and parent must use the same identity representation".into());
                }
                Ok(cell)
            })
            .transpose()?;
        let type_hash = if let Some(cell) = &view_input {
            crate::context::with(|c| c.store.cell_result(cell))?
                .ok_or(CoreError::Preparing)?
                .type_hash
        } else {
            let parent_type = parent_cell
                .as_ref()
                .map(|cell| {
                    crate::context::with(|c| {
                        c.store
                            .cell_result(cell)?
                            .map(|r| r.type_hash)
                            .ok_or(CoreError::Preparing)
                    })
                })
                .transpose()?;
            hash(&(
                "nominal",
                &namespace,
                name,
                &representation_hash,
                &parent_type,
            ))?
        };
        let cell = if let Some(cell) = view_input {
            cell
        } else {
            complete(
                CellFormula {
                    operation: "dimension".into(),
                    inputs: std::iter::once(input).chain(parent_cell).collect(),
                    literals: json!({"namespace":namespace,"source":name,"identity":identity}),
                },
                type_hash.clone(),
                json!({"nominal":name,"representation":representation_hash}),
            )?
        };
        let address = handle("cell-dimension-address", &type_hash)?;
        let key = view
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("a{address}"));
        let kind = storage(&representation)?["kind"].clone();
        let mut node = crate::sets::Node::syntax(
            key.clone(),
            if parent.is_some() {
                "refinement"
            } else {
                "atom"
            },
        );
        node.parent = parent.as_ref().and_then(Value::as_str).unwrap_or("").into();
        node.name = name.into();
        node.base_union = true;
        node.storage = kind.as_str().unwrap_or("string").into();
        if view.is_none() {
            crate::context::with_sets(|e| e.insert(node))?;
        }
        let facade = handle("cell-dimension-facade", &cell)?;
        let plan = handle("cell-dimension-plan", &cell)?;
        crate::context::with(|c| c.store.mark_definition_plan(plan))?;
        crate::context::with(|c| {
            c.store.cell_bind(
                &namespace,
                name,
                &CellName {
                    cell: cell.clone(),
                    metadata: json!({"facade":facade,"type":key,"definition":record["location"]}),
                },
            )
        })?;
        // Cached constructors do not consume the old display counter. A new
        // formula must not replace another model with the same proposed label.
        let occupied =
            crate::context::with(|c| c.store.cell_name(crate::storage::PROJECT_MODELS, &proposed))?
                .is_some_and(|binding| binding.cell != cell);
        let proposed = if occupied {
            format!("cell_{}", cell.0)
        } else {
            proposed
        };
        let source_name = source_symbol(&cell, &proposed)?;
        let parent_facade = parent
            .as_ref()
            .map(|v| {
                type_facade(
                    text(v)?,
                    &self.type_facades,
                    &self.named_types,
                    None,
                    &Value::Null,
                )
            })
            .transpose()?;
        let d = Dimension {
            name: name.into(),
            doc: record["doc"].clone(),
            source_name,
            key: key.clone(),
            cell: cell.clone(),
            facade,
            plan,
            row: 0,
            identity,
            alias: view.is_some(),
            parent: parent_facade,
            row_fields: record["row_fields"] == true,
            representation: type_facade(
                &representation,
                &self.type_facades,
                &self.named_types,
                None,
                &record["sets"]["names"],
            )?,
            row_type: text(&record["record_type"])?.into(),
            location: record["location"].clone(),
            fields: BTreeMap::new(),
            variants: Vec::new(),
            constraints: Vec::new(),
        };
        self.values.insert(token.into(), json!(facade));
        self.projections.insert(facade, token.into());
        self.cells.insert(facade, cell);
        self.values.insert(format!("{token}:type"), json!(key));
        self.named_types.insert(key.clone(), d.cell.clone());
        self.type_facades.insert(key.clone(), facade);
        let definition = d.cell.0.clone();
        p.dimensions.entry(definition.clone()).or_insert(d);
        self.finish_dimension(project, &definition, text(&record["null"])?)
    }
    pub(super) fn finish_dimension(
        &mut self,
        project: &str,
        token: &str,
        null: &str,
    ) -> Result<()> {
        let p = self.projects.get_mut(project).ok_or("unknown project")?;
        let d = p.dimensions.get_mut(token).ok_or("unknown dimension")?;
        let repr = d.representation;
        let mut schema = Vec::new();
        if let Some(identity) = &d.identity {
            schema.push(json!({"name":identity,"kind":storage(&d.key)?["kind"],"nullable":false,"unique":true,"type_key":d.key}));
        }
        for field in d.fields.values().filter(|f| !f.identity) {
            let result = crate::set_requests::evaluate(&scalar(&field.returns, null))?;
            let scalar = &result["value"];
            schema.push(json!({"name":field.internal,"kind":storage(text(&scalar["type"])?)?["kind"],
                "nullable":scalar["nullable"],"unique":field.unique,"type_key":field.returns,"description":field.doc,"unused":field.unused}));
        }
        let reverse = crate::context::with(|c| c.store.cell_name(&d.cell.0, "@reverse"))?
            .and_then(|binding| binding.metadata["plan"].as_u64())
            .map(|id| id as usize);
        crate::catalog::register_plans(decode_plans(
            json!([{"id":d.plan,"tag":"model","name":d.source_name,"identity":d.identity,"variants":d.variants,"reverse":reverse,"fact_domain":if d.identity.is_none(){Some(&d.key)}else{None},"schema":schema}]),
        )?)?;
        let mut fields = BTreeMap::new();
        if let Some(name) = &d.identity {
            let identity = metric(
                p.native,
                d.plan,
                name,
                &d.key,
                null,
                "scalar",
                &BTreeMap::new(),
                &d.location,
                &Value::Null,
                true,
                false,
            )?;
            fields.insert(name.clone(), identity);
        }
        for f in d.fields.values().filter(|f| !f.identity) {
            fields.insert(f.internal.clone(), f.native);
        }
        d.row = metric(
            p.native,
            d.plan,
            &d.source_name,
            &d.row_type,
            null,
            "row",
            &fields,
            &d.location,
            &d.doc,
            false,
            false,
        )?;
        let members = d
            .fields
            .values()
            .map(|f| f.cell.clone())
            .chain(d.constraints.iter().cloned())
            .collect::<Vec<_>>();
        let composition = CellFormula {
            operation: "composition".into(),
            inputs: members,
            literals: json!(d.fields.values().map(|f| &f.name).collect::<Vec<_>>()),
        };
        let mut member_types = crate::context::with(|c| {
            d.fields
                .values()
                .map(|f| {
                    let result = c.store.cell_result(&f.cell)?.ok_or(CoreError::Preparing)?;
                    Ok(json!({"name":f.name,"type":result.type_hash,"value":result.value}))
                })
                .collect::<Result<Vec<_>>>()
        })?;
        for constraint in &d.constraints {
            let result = crate::context::with(|c| c.store.cell_result(constraint))?
                .ok_or(CoreError::Preparing)?;
            member_types.push(json!({"constraint":result.value,"type":result.type_hash}));
        }
        let composition = complete(
            composition,
            hash(&member_types)?,
            json!({"members":member_types}),
        )?;
        crate::context::with(|c| {
            c.store.cell_bind(
                &d.cell.0,
                "*",
                &CellName {
                    cell: composition.clone(),
                    metadata: json!({"facade":d.facade}),
                },
            )
        })?;
        let row_facade = handle("cell-row-facade", &d.cell)?;
        definition(
            row_facade,
            json!({"kind":"Metric","cell":composition.0,"native_id":d.row,"project":p.facade}),
            false,
        )?;
        crate::context::with(|c| {
            let previous = c
                .store
                .cell_name(crate::storage::PROJECT_MODELS, &d.source_name)?;
            if previous.is_none_or(|binding| binding.metadata["explicit"] != true) {
                c.store.cell_bind(
                    crate::storage::PROJECT_MODELS,
                    &d.source_name,
                    &CellName {
                        cell: d.cell.clone(),
                        metadata: json!({"facade":row_facade}),
                    },
                )?;
            }
            Ok::<(), CoreError>(())
        })?;
        let mut properties = BTreeMap::new();
        for f in d.fields.values().filter(|f| !f.identity) {
            properties.insert(f.internal.clone(),json!({"source":d.facade,"returns":f.dtype,"unique":f.unique,"unused":f.unused,"doc":f.doc}));
        }
        let catalog = if d.row_fields || d.fields.values().any(|f| f.imported) {
            std::iter::once(d.facade)
                .chain(d.fields.values().filter(|f| f.imported).map(|f| f.facade))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        definition(
            d.facade,
            json!({"kind":"Dimension","cell":d.cell.0,"key":d.key,"name":d.name,"named":true,"alias":d.alias,"definition":d.location,
            "description":d.doc,"owner":{"project":p.facade,"dtype":d.facade,"value":row_facade,"representation":repr,"declared_parent":d.parent,"catalog":catalog,"lifted_fields":{},"row_fields":d.row_fields,"declared_fields":d.fields.values().map(|field|(field.name.clone(),true)).collect::<BTreeMap<_,_>>()},
            "metadata":{"name":d.name,"base":repr,"parent":d.parent,"properties":properties},
            "shape":null,"canonical":null,"literal_variants":null}),
            false,
        )?;
        crate::catalog::evaluate(
            &json!({"method":"source","project":p.native,"type":d.key,"source":{"plan":d.plan,"identity":d.identity}}),
        )?;
        Ok(())
    }
}
