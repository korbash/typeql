//! Member cells, variants and dimension references.
use super::*;

impl Graph {
    pub(super) fn variants(&mut self, record: &Value) -> Result<()> {
        let project = text(&record["project"])?;
        let domain = self.editable_domain(project, text(&record["domain"])?)?;
        let p = self.projects.get(project).ok_or("unknown project")?;
        let d = p.dimensions.get(&domain).ok_or("unknown variant domain")?;
        let alternatives = record["alternatives"]
            .as_array()
            .ok_or("dimension variants must be non-empty")?;
        if alternatives.is_empty() {
            return Err("dimension variants must be non-empty".into());
        }
        let mut inputs = Vec::new();
        let mut formulas = Vec::new();
        for alternative in alternatives {
            let mut names = Vec::new();
            for (name, value) in alternative.as_object().ok_or("invalid dimension variant")? {
                let field = d
                    .fields
                    .values()
                    .find(|field| &field.name == name)
                    .ok_or_else(|| format!("unknown variant metric {name}"))?;
                let dtype = if let Some(reference) = value.get("type") {
                    crate::context::with_sets(|e| {
                        for node in value["sets"]
                            .as_array()
                            .or_else(|| value["sets"]["nodes"].as_array())
                            .into_iter()
                            .flatten()
                        {
                            e.insert(
                                serde_json::from_value(node.clone())
                                    .map_err(|err| CoreError::Invalid(err.to_string()))?,
                            )?;
                        }
                        Ok(())
                    })?;
                    self.type_reference_cell(reference)?
                } else {
                    let literal = &value["literal"];
                    let primitive = if literal.is_string() {
                        "String"
                    } else if literal.is_number() {
                        "Number"
                    } else if literal.is_boolean() {
                        "Bool"
                    } else {
                        "Null"
                    };
                    let builtin = crate::context::with(|c| c.store.cell_name("@sdk", primitive))?
                        .ok_or("unknown variant literal type")?;
                    let key = text(&builtin.metadata["key"])?;
                    let key=crate::context::with_sets(|e| crate::membership::literal(e, literal, key))?;
                    type_cell(&key,&self.named_types)?
                };
                inputs.push(field.cell.clone());
                inputs.push(dtype);
                names.push(name.clone());
            }
            formulas.push(names);
        }
        let constraint = complete_record(record,
            CellFormula {
                operation: "variants".into(),
                inputs: (inputs)
                    .into_iter()
                    .map(crate::storage::CellInput::Cell)
                    .collect(),
                literals: json!(formulas),
            })?;
        let p = self.projects.get_mut(project).unwrap();
        let d = p.dimensions.get_mut(&domain).unwrap();
        d.constraints = vec![constraint];
        let null = record["null"].as_str().ok_or("missing variant null type")?;
        self.pending_dimensions
            .insert((project.into(), domain, null.into()));
        Ok(())
    }
    pub(super) fn dimension_reference(&self, reference: &str) -> Result<String> {
        let facade = self
            .values
            .get(reference)
            .ok_or("unknown dimension reference")?;
        self.cells
            .get(&integer(facade)?)
            .map(|cell| cell.0.clone())
            .ok_or_else(|| "reference is not a dimension".into())
    }
    pub(super) fn field(&mut self, record: &Value) -> Result<()> {
        // Schema row bindings retain their explicit physical adapter until Step 5.
        // Ordinary declarations never require one owner, row or catalogue.
        if record["schema_field"] == true { return self.schema_field(record); }
        let domain=self.construction_input(&record["domain"])?;
        let key=metric_declaration_key(record,&domain)?;
        crate::context::with(|c|c.store.cell_check_metric_declaration(&key,&record["ref"]))?;
        let cell=complete_record(record,self.construction_formula(record)?)?;
        let name=text(&record["name"])?;
        let namespace=text(&record["namespace"])?;
        crate::context::with(|c|c.store.cell_bind(namespace,name,&CellName{source:None,cell:cell.clone(),metadata:json!({
            "kind":"metric-declaration","declaration_ref":record["ref"],
            "definition":record["location"],"explicit_doc":record["doc"],"doc":c.store.name_documentation(&record["location"],&record["doc"])?})}))?;
        let facade=self.cell_view(&cell,Some(&crate::storage::CellNameKey{namespace:namespace.into(),name:name.into()}))?;
        self.cells.insert(facade,cell);
        self.values.insert(text(&record["ref"])?.into(),json!(facade));
        self.projections.insert(facade,text(&record["ref"])?.into());
        Ok(())
    }
    /// Physical schema contracts alone still populate the retained row adapter.
    fn schema_field(&mut self, record: &Value) -> Result<()> {
        let project = text(&record["project"])?;
        let domain = self.editable_domain(project, text(&record["domain"])?)?;
        let token = text(&record["ref"])?;
        let returns = self.resolve(&record["returns"])?;
        let mut returns = text(&returns)?.to_owned();
        let formula=self.construction_formula(record)?;
        let key=metric_declaration_key(record,&CellId(domain.clone()))?;
        crate::context::with(|c|c.store.cell_check_metric_declaration(&key,&record["ref"]))?;
        let p = self.projects.get_mut(project).ok_or("unknown project")?;
        let proposed = text(&record["name"])?;
        let d = p
            .dimensions
            .get_mut(&domain)
            .ok_or("unknown field domain")?;
        let name = text(&record["name"])?;
        let null = text(&record["null"])?;
        if record["nullable"] == true {
            returns = crate::context::with_sets(|e| e.combine("union", &returns, null))?;
        }
        if record["unique"] == true && !crate::context::with_sets(|e| e.disjoint(&returns, null))? {
            return Err("invertible metric cannot return null on its domain".into());
        }
        let identity=record["identity"]==true || record["inverse_alias"]==true;
        let cell=complete_record(record,formula)?;
        let facade = handle("cell-field-facade", &cell)?;
        let declaration = handle("cell-field-declaration", &cell)?;
        let internal = if identity {
            d.identity
                .clone()
                .ok_or("dimension has no scalar identity")?
        } else {
            source_symbol(&cell, proposed)?
        };
        let raw_returns = if record["identity"] == true {
            d.key.as_str()
        } else {
            returns.as_str()
        };
        let native = metric(
            p.native,
            d.plan,
            &internal,
            raw_returns,
            null,
            "scalar",
            &BTreeMap::new(),
            &d.location,
            &record["doc"],
            record["unique"] == true,
            record["unused"] == true,
        )?;
        self.projections.insert(declaration, token.into());
        let dtype = type_facade(
            &returns,
            &self.type_facades,
            &self.named_types,
            None,
            &record["sets"]["names"],
        )?;
        let field = Field {
            name: name.into(),
            cell: cell.clone(),
            facade,
            native,
            internal: internal.clone(),
            returns: returns.clone(),
            dtype,
            doc: record["doc"].clone(),
            unique: record["unique"] == true,
            identity,
            imported: true,
            unused: record["unused"] == true,
            location: record["location"].clone(),
        };
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{"value":native,"dtype":dtype,"project":p.facade,
            "source":d.facade,"domain":d.facade,"definition":field.location,"native_id":declaration,"name":name,"internal":internal,"doc":field.doc,
            "declaration":true,"identity":record["identity"]==true,"inverse":field.unique,"formula":false,"imported":true,"result_local":false,"components":[]}}))?;
        crate::catalog::register_declarations(json!([{"id":declaration,"cell":cell.0,"project":p.native,"name":name,"domain":d.key,"result":returns,"definition":field.location,"doc":field.doc,"identity":record["identity"]==true,
            "application":{"value":native,"domain":d.row,"internal":internal,"formula":false,"identity":record["identity"]==true,"source_type":{"tag":"plan","id":d.plan},"graph":{"version":1,"arena":true,"plans":[{"id":d.plan,"tag":"model","identity":d.identity}],"source":{"tag":"unit"}}}}]).as_array().unwrap())?;
        bind_declaration(
            &mut self.declaration_bindings,
            text(&record["namespace"] )?,
            name,
            &cell,
            facade,
            declaration,
            record,
            &returns,
        )?;
        d.fields.insert(format!("{name}:{}", cell.0), field);
        self.cells.insert(facade, cell);
        self.values.insert(token.into(), json!(facade));
        self.projections.insert(facade, token.into());
        self.values
            .insert(format!("{token}:native"), json!(declaration));
        self.pending_dimensions
            .insert((project.into(), domain.into(), null.into()));
        Ok(())
    }
}
