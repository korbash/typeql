//! One store project and its namespace bindings.
use super::*;

impl Graph {
    pub(super) fn project(&mut self, record: &Value) -> Result<()> {
        self.declaration_bindings.clear();
        let token = text(&record["ref"])?;
        let native = handle("store-project", &())?;
        crate::context::with(|c| {
            c.store
                .evaluate(&json!({"method":"scope","id":native,"selector":"project:model"}))
        })?;
        let facade = handle("store-project-facade", &())?;
        let project = Project {
            display_sequence: 0,
            native,
            facade,
            name: record["name"].as_str().unwrap_or("typeql").into(),
            dialect: record["dialect"].as_str().unwrap_or("snowflake").into(),
            dimensions: BTreeMap::new(),
            namespaces: BTreeMap::new(),
            namespace_order: Vec::new(),
            namespace_facades: BTreeMap::new(),
        };
        definition(
            facade,
            json!({"kind":"Project","native_id":native,"name":project.name,"dialect":project.dialect,
            "namespaces":{},"namespace_order":[],"declarations":{},"models":{},"materializations":{},"reverse":{}}),
            true,
        )?;
        self.register_builtins(record)?;
        self.values.insert(format!("{token}:native"), json!(native));
        self.values.insert(token.into(), json!(facade));
        self.projections.insert(facade, token.into());
        self.projects.insert(String::new(), project);
        Ok(())
    }
    pub(super) fn project_metadata(&mut self, record: &Value) -> Result<()> {
        let value = self.resolve(&record["value"])?;
        let project = text(&record["project"])?;
        if !self.projects.contains_key(project) {
            return Err("unknown metadata project".into());
        }
        let scope = match record["slot"].as_str() {
            Some("models") => crate::storage::PROJECT_MODELS,
            Some("materializations") => crate::storage::PROJECT_MATERIALIZATIONS,
            _ => return Err("unknown project reference slot".into()),
        };
        let expression = self.expression(&value)?;
        crate::context::with(|c| {
            c.store.cell_bind(
                scope,
                text(&record["name"])?,
                &CellName {
                    cell: expression.cell,
                    metadata: json!({"facade":value,"explicit":true}),
                },
            )
        })?;
        Ok(())
    }
    pub(super) fn namespace(&mut self, record: &Value) -> Result<()> {
        let p = self
            .projects
            .get_mut(text(&record["project"])?)
            .ok_or("unknown namespace project")?;
        let token = text(&record["ref"])?;
        let name = text(&record["name"])?;
        let native = integer(&crate::context::with(|c| {
            c.store.evaluate(&json!({"method":"scope","parent_id":p.native,"selector":format!("namespace:{name}"),"path":record["location"]["path"]}))
        })?)?;
        let facade = handle("namespace-facade", &name)?;
        self.values.insert(token.into(), json!(facade));
        self.projections.insert(facade, token.into());
        self.values.insert(format!("{token}:native"), json!(native));
        p.namespaces.insert(
            token.into(),
            Namespace {
                native,
                facade,
                name: name.into(),
                members: BTreeMap::new(),
                definitions: BTreeMap::new(),
                imports: Vec::new(),
                presentation: json!({}),
            },
        );
        p.namespace_facades.insert(format!("s:{name}"), facade);
        p.namespace_order.push(name.into());
        let cell = complete(
            CellFormula {
                operation: "namespace".into(),
                inputs: vec![],
                literals: json!(name),
            },
            hash(&"namespace")?,
            json!({"name":name}),
        )?;
        crate::context::with(|c| {
            c.store.cell_bind(
                crate::storage::PROJECT_NAMESPACES,
                name,
                &CellName {
                    cell,
                    metadata: json!({"facade":facade,"order":p.namespace_order.len()}),
                },
            )
        })?;
        self.pending_namespaces
            .insert((text(&record["project"])?.into(), token.into()));
        Ok(())
    }
    pub(super) fn namespace_metadata(&mut self, record: &Value) -> Result<()> {
        let project = text(&record["project"])?;
        let p = self
            .projects
            .get_mut(project)
            .ok_or("unknown namespace project")?;
        let ns = p
            .namespaces
            .get_mut(text(&record["namespace"])?)
            .ok_or("unknown namespace")?;
        if let Some(imports) = record["imports"].as_array() {
            ns.imports = imports
                .iter()
                .map(|v| text(v).map(str::to_owned))
                .collect::<Result<_>>()?;
        }
        if record["presentation"].is_object() {
            ns.presentation = record["presentation"].clone();
        }
        self.pending_namespaces
            .insert((project.into(), text(&record["namespace"])?.into()));
        Ok(())
    }
    pub(super) fn export(&mut self, record: &Value) -> Result<()> {
        let target = self.resolve(&record["value"])?;
        let value = if let Some(id) = target.as_u64() {
            id
        } else {
            type_facade(
                text(&target)?,
                &self.type_facades,
                &self.named_types,
                None,
                &Value::Null,
            )?
        };
        let exported_cell = if let Some(cell) = self.cells.get(&value) {
            Some(cell.clone())
        } else if let Some(key) = target.as_str() {
            Some(type_cell(&key, &self.named_types)?)
        } else {
            None
        };
        let p = self
            .projects
            .get_mut(text(&record["project"])?)
            .ok_or("unknown export project")?;
        let ns = p
            .namespaces
            .get_mut(text(&record["namespace"])?)
            .ok_or("unknown export namespace")?;
        let name = text(&record["name"])?;
        ns.members.insert(format!("s:{name}"), value);
        // Callable exports are Lua code, rather than formula declarations.
        // Keep their code aliases until the remaining code-binding index goes.
        if exported_cell.is_none() {
            crate::context::with(|c| {
                c.store.evaluate(&json!({"method":"bind","scope_id":ns.native,"name":name,"target_id":value,"path":record["location"]["path"],"line":record["location"]["line"]}))
            })?;
        }
        ns.definitions
            .insert(name.into(), record["location"].clone());
        if let Some(cell) = exported_cell {
            crate::context::with(|c| {
                c.store.cell_bind(
                    &ns.name,
                    name,
                    &CellName {
                        cell: cell.clone(),
                        metadata: json!({"facade":value,"definition":record["location"]}),
                    },
                )
            })?;
        }
        self.pending_namespaces.insert((
            text(&record["project"])?.into(),
            text(&record["namespace"])?.into(),
        ));
        Ok(())
    }
}
impl Project {
    pub(super) fn publish_namespaces(
        &self,
        changed: &std::collections::BTreeSet<String>,
    ) -> Result<()> {
        let spaces = self
            .namespace_order
            .iter()
            .map(|name| {
                let ns = self
                    .namespaces
                    .values()
                    .find(|ns| &ns.name == name)
                    .unwrap();
                json!({"name":ns.name,"imports":ns.imports})
            })
            .collect::<Vec<_>>();
        crate::namespaces::evaluate(&json!({"method":"imports","spaces":spaces}))?;
        for ns in changed.iter().filter_map(|key| self.namespaces.get(key)) {
            let imports = ns
                .imports
                .iter()
                .map(|name| {
                    self.namespaces
                        .values()
                        .find(|ns| &ns.name == name)
                        .map(|ns| ns.native)
                        .ok_or_else(|| CoreError::Invalid(format!("unknown namespace {name}")))
                })
                .collect::<Result<Vec<_>>>()?;
            crate::context::with(|c| {
                c.store.evaluate(&json!({"method":"scope","id":ns.native,"parent_id":self.native,"selector":format!("namespace:{}",ns.name),"imports":imports}))
            })?;
        }
        for ns in changed.iter().filter_map(|key| self.namespaces.get(key)) {
            let mut members = BTreeMap::new();
            for (name, fallback) in &ns.members {
                let value = crate::context::with(|c| {
                    let Some(binding) =
                        c.store.cell_name(&ns.name, name.trim_start_matches("s:"))?
                    else {
                        return Ok(*fallback);
                    };
                    if c.store.cell_result(&binding.cell)?.is_none() {
                        return Err(CoreError::Preparing);
                    }
                    integer(&binding.metadata["facade"])
                })?;
                members.insert(name.clone(), value);
            }
            let descriptor = json!({"kind":"Namespace","project":self.facade,"native_id":ns.native,"name":ns.name,
                "imports":ns.imports,"members":members,"definitions":ns.definitions,"title":ns.presentation["title"],"description":ns.presentation["description"],"layer":ns.presentation["layer"]});
            let descriptor = crate::context::with(|c| c.store.cell_namespace_view(descriptor))?;
            definition(ns.facade, descriptor, true)?;
        }
        Ok(())
    }
}
