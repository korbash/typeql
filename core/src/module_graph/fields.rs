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
        let domain=self.construction_input(&record["domain"])?;
        let key=metric_declaration_key(record,&domain)?;
        crate::context::with(|c|c.store.cell_check_metric_declaration(&key,&domain))?;
        let cell=complete_record(record,self.construction_formula(record)?)?;
        let namespace=text(&record["namespace"])?;
        crate::context::with(|c|c.store.cell_bind(namespace,&key.storage_name(),&CellName{source:None,cell:cell.clone(),metadata:json!({
            "kind":"metric-declaration","declaration_ref":record["ref"],
            "definition":record["location"],"explicit_doc":record["doc"],"doc":c.store.name_documentation(&record["location"],&record["doc"])?})}))?;
        self.validate_metric_family(record,&key.namespace,&key.name)?;
        let facade=self.cell_view(&cell,Some(&key.name_key()))?;
        self.cells.insert(facade,cell);
        self.values.insert(text(&record["ref"])?.into(),json!(facade));
        self.projections.insert(facade,text(&record["ref"])?.into());
        Ok(())
    }
}
