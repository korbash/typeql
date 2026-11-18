//! Dimension definition cells and their native row projections.
use super::*;

impl Graph {
    pub(super) fn dimension(&mut self, declaration: crate::lua_boundary::DimensionDeclaration, foreign: bool) -> Result<()> {
        let location = json!(declaration.location);
        let token = declaration.reference.clone();
        let name = declaration.name.clone();
        let namespace = declaration.namespace.clone();
        match self.install_dimension(declaration, foreign, &location) {
            Err(CoreError::Invalid(cause)) => {
                let previous = if cause.starts_with("duplicate export ") {
                    crate::context::with(|c| c.store.cell_name(&namespace, &name))?
                } else { None };
                let related = previous.map(|previous| json!([previous.metadata["definition"],location])).unwrap_or(Value::Null);
                let cell = complete_at(CellFormula {operation:"error".into(),inputs:vec![],literals:json!(cause)},
                    &location,&related,None,&name)?;
                let view = self.cell_view(&cell, None)?;
                self.cells.insert(view, cell);
                self.values.insert(token, AddressValue::Handle(view));
                Ok(())
            }
            result => result,
        }
    }

    fn install_dimension(&mut self, declaration: crate::lua_boundary::DimensionDeclaration, foreign: bool, location: &Value) -> Result<()> {
        use crate::semantic_plan::{identity::{BaseIdentity, NominalDeclKey}, Type};
        use crate::storage::CellInput;

        if foreign { return Err("value belongs to another project".into()); }
        let crate::lua_boundary::DimensionDeclaration {
            reference: token, name, namespace, representation, representation_project: _, parent, view, record_type, null,
            location: _, identity_name, sets, simple, has_identity, row_fields, doc,
        } = declaration;
        crate::context::with(|c| c.store.cell_check_dimension_declaration(&namespace,&name,&json!(token)))?;
        if let Some(sets) = sets {
            crate::context::with_sets(|engine| {
                for node in sets.nodes { engine.insert(node)?; }
                Ok(())
            })?;
        }

        let representation_key = self.project_type(representation.clone())?;
        let representation_type = self.declaration_operand(representation, true)?;
        let view_key = view.clone().map(|input| self.project_type(input)).transpose()?;
        let view_cell = view.map(|input| self.declaration_operand(input, true)).transpose()?;
        let parent_key = parent.clone().map(|input| self.project_type(input)).transpose()?;
        let parent_cell = parent_key.as_ref().map(|key| self.named_types.get(key).cloned()
            .ok_or("dimension parent must belong to the same project")).transpose()?;
        let identity = has_identity.then(|| identity_name.unwrap_or_else(|| "__fact".into()));
        if let Some(parent) = &parent_key {
            if identity.is_none() || storage(parent)?["kind"] != storage(&representation_key)?["kind"] {
                return Err("child and parent must use the same identity representation".into());
            }
        }
        let cell = match view_cell {
            Some(cell) => cell,
            None => complete_at(CellFormula {
                operation: "dimension".into(),
                inputs: std::iter::once(representation_type).chain(parent_cell).map(CellInput::Cell).collect(),
                literals: json!({"namespace":namespace,"source":name,"identity":identity}),
            },location,&Value::Null,None,&name)?,
        };
        let nominal = NominalDeclKey {namespace:namespace.clone(),name:name.clone()};
        let key = if let Some(view) = &view_key {
            view.clone()
        } else if let Some(parent) = &parent_key {
            let parent = crate::context::with_sets(|engine| Type::capture(engine,parent))?;
            crate::semantic_plan::identity::subset_key(&nominal,&parent.hash()?)?
        } else {
            BaseIdentity::Declared(nominal).key()?
        };
        let kind = storage(&representation_key)?["kind"].as_str().unwrap_or("string").to_owned();
        if view_key.is_none() {
            let mut node = crate::sets::Node::syntax(key.clone(), if parent_key.is_some() {"refinement"} else {"atom"});
            node.parent = parent_key.clone().unwrap_or_default();
            node.name = name.clone();
            node.base_union = true;
            node.storage = kind;
            crate::context::with_sets(|engine| engine.insert(node))?;
        }

        let project = self.project.as_mut().ok_or("unknown declaration project")?;
        let proposed = if simple {
            project.display_sequence += 1;
            format!("{}_d{}", name, project.display_sequence)
        } else { name.clone() };
        let facade = handle("cell-dimension-facade", &cell)?;
        let plan = handle("cell-dimension-plan", &cell)?;
        let doc = json!(doc);
        crate::context::with(|c| c.store.cell_bind(
            &namespace, &name, &CellName {
                source:None,cell:cell.clone(),metadata:json!({
                    "kind":"dimension-declaration","declaration_ref":token,"facade":facade,"type":key,
                    "definition":location,"explicit_doc":doc,"doc":c.store.name_documentation(location,&doc)?,
                }),
            },
        ))?;
        let source_name = source_symbol(&cell, &proposed)?;
        let parent = parent_key.as_ref().map(|key| type_facade(key,&self.type_facades,&self.named_types,None,&Value::Null)).transpose()?;
        let representation = type_facade(&representation_key,&self.type_facades,&self.named_types,None,&Value::Null)?;
        let dimension = Dimension {
            name, doc, source_name, key: key.clone(), cell: cell.clone(), facade, plan, identity,
            alias: view_key.is_some(), parent, row_fields, representation, row_type: record_type,
            location: location.clone(),
        };
        self.values.insert(token.clone(),AddressValue::Handle(facade));
        self.projections.insert(facade,token.clone());
        self.cells.insert(facade,cell.clone());
        self.values.insert(format!("{token}:type"),AddressValue::Type(key.clone()));
        self.named_types.insert(key.clone(),cell.clone());
        self.type_facades.insert(key,facade);
        project.dimensions.entry(cell.0.clone()).or_insert(dimension);
        self.finish_dimension(&cell.0,&null)
    }
    pub(super) fn finish_dimension(
        &mut self,
        token: &str,
        null: &str,
    ) -> Result<()> {
        let p = self.project.as_mut().ok_or("unknown project")?;
        let d = p.dimensions.get_mut(token).ok_or("unknown dimension")?;
        let repr = d.representation;
        let schema = if let Some(name) = &d.identity {
            vec![crate::catalog::Column {
                name: name.clone(), unique: true, type_key: Some(d.key.clone()),
                ..Default::default()
            }]
        } else { vec![] };
        crate::catalog::register_plans(vec![crate::catalog::Plan {
            id: d.plan as usize, tag: "model".into(), name: d.source_name.clone(),
            identity: d.identity.clone(), fact_domain: d.identity.is_none().then(|| d.key.clone()),
            schema, ..Default::default()
        }])?;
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
        let row = metric(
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
        let composition=compose_current_names(&d.cell.0,std::iter::empty())?;
        crate::context::with(|c| {
            c.store.cell_bind_composition(
                &d.cell.0,
                &CellName {source:None,
                    cell: composition.clone(),
                    metadata: json!({}),
                },
            )
        })?;
        let row_facade = handle("cell-row-facade", &d.cell)?;
        definition(
            row_facade,
            json!({"kind":"Metric","cell":composition.0,"native_id":row,"project":p.facade}))?;
        let catalog = if d.row_fields { vec![d.facade] } else { vec![] };
        definition(
            d.facade,
            json!({"kind":"Dimension","cell":d.cell.0,"key":d.key,"name":d.name,"named":true,"alias":d.alias,"definition":d.location,
            "description":d.doc,"owner":{"project":p.facade,"dtype":d.facade,"value":row_facade,"representation":repr,"declared_parent":d.parent,"catalog":catalog,"lifted_fields":{},"row_fields":d.row_fields,"declared_fields":{}},
            "metadata":{"name":d.name,"base":repr,"parent":d.parent,"properties":{}},
            "shape":null,"canonical":null,"literal_variants":null}))?;
        crate::context::with(|c| c.catalog.borrow_mut().bind_dimension_source(
            p.native, &d.key, crate::catalog::DimensionSource {
                plan: Some(d.plan), identity: d.identity.clone(), expression: None, source_id: None,
            },
        ))?;
        Ok(())
    }
}
