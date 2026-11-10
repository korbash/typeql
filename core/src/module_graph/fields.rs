//! Member cells, variants and dimension references.
use super::*;

impl Graph {
    pub(super) fn variants(&mut self, record: &Value) -> Result<()> {
        let project = text(&record["project"])?;
        let domain = self.dimension_reference(text(&record["domain"])?)?;
        let p = self.projects.get(project).ok_or("unknown project")?;
        let d = p.dimensions.get(&domain).ok_or("unknown variant domain")?;
        let alternatives = record["alternatives"]
            .as_array()
            .ok_or("dimension variants must be non-empty")?;
        if alternatives.is_empty() {
            return Err("dimension variants must be non-empty".into());
        }
        let mut variants = Vec::new();
        let mut inputs = Vec::new();
        let mut formulas = Vec::new();
        for alternative in alternatives {
            let mut fields = BTreeMap::new();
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
                    text(&self.resolve(reference)?)?.to_owned()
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
                    crate::context::with_sets(|e| crate::membership::literal(e, literal, key))?
                };
                if !crate::context::with_sets(|e| e.subtype(&dtype, &field.returns))? {
                    return Err(format!("variant is outside metric contract {name}").into());
                }
                inputs.push(field.cell.clone());
                inputs.push(type_cell(&dtype, &self.named_types)?);
                names.push(name.clone());
                fields.insert(field.internal.clone(), dtype);
            }
            variants.push(fields);
            formulas.push(names);
        }
        let input_types = crate::context::with(|c| {
            inputs
                .iter()
                .map(|cell| {
                    c.store
                        .cell_result(cell)?
                        .ok_or(CoreError::Preparing)
                        .map(|r| r.type_hash)
                })
                .collect::<Result<Vec<_>>>()
        })?;
        let types = json!({"names":formulas,"inputs":input_types});
        let constraint = complete(
            CellFormula {
                operation: "variants".into(),
                inputs,
                literals: json!(formulas),
            },
            hash(&types)?,
            types,
        )?;
        let p = self.projects.get_mut(project).unwrap();
        let d = p.dimensions.get_mut(&domain).unwrap();
        d.variants = variants.clone();
        d.constraints = vec![constraint];
        crate::catalog::evaluate(&json!({"method":"variants","plan":d.plan,"variants":variants}))?;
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
        let project = text(&record["project"])?;
        let domain = self.dimension_reference(text(&record["domain"])?)?;
        let token = text(&record["ref"])?;
        let returns = self.resolve(&record["returns"])?;
        let mut returns = text(&returns)?.to_owned();
        let p = self.projects.get_mut(project).ok_or("unknown project")?;
        let proposed = if record["lowered"] == true {
            p.display_sequence += 1;
            format!("m{}_{}", p.display_sequence, text(&record["name"])?)
        } else {
            text(&record["name"])?.into()
        };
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
        let result = type_cell(&returns, &self.named_types)?;
        let identity = record["identity"] == true || record["inverse_alias"] == true;
        let returned =
            crate::context::with(|c| c.store.cell_result(&result))?.ok_or(CoreError::Preparing)?;
        let domain_type =
            crate::context::with(|c| c.store.cell_result(&d.cell))?.ok_or(CoreError::Preparing)?;
        let value = json!({"domain":domain_type.value,"returns":returned.value,"identity":record["identity"]==true,"unique":record["unique"]==true,"unused":record["unused"]==true});
        let type_hash = hash(&(
            &domain_type.type_hash,
            &returned.type_hash,
            record["identity"] == true,
            record["unique"] == true,
            record["unused"] == true,
        ))?;
        let cell = complete(
            CellFormula {
                operation: if record["identity"] == true {
                    "identity-field"
                } else if record["inverse_alias"] == true {
                    "identity-representation"
                } else {
                    "source-field"
                }
                .into(),
                inputs: vec![d.cell.clone(), result.clone()],
                literals: json!({"column":name,"unique":record["unique"]==true,"unused":record["unused"]==true}),
            },
            type_hash,
            value,
        )?;
        let facade = handle("cell-field-facade", &cell)?;
        let declaration = handle("cell-field-declaration", &cell)?;
        let internal = if identity {
            d.identity
                .clone()
                .ok_or("dimension has no scalar identity")?
        } else {
            source_symbol(&cell, &proposed)?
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
            declaration,
            internal: internal.clone(),
            returns: returns.clone(),
            dtype,
            doc: record["doc"].clone(),
            unique: record["unique"] == true,
            identity,
            imported: record["lowered"] == false,
            unused: record["unused"] == true,
            location: record["location"].clone(),
        };
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{"value":native,"dtype":dtype,"project":p.facade,
            "source":d.facade,"domain":d.facade,"definition":field.location,"native_id":declaration,"name":name,"internal":internal,"doc":field.doc,
            "declaration":true,"identity":record["identity"]==true,"inverse":field.unique,"formula":false,"imported":record["lowered"]==false,"result_local":false,"components":[]}}),
            false,
        )?;
        crate::catalog::evaluate(
            &json!({"method":"register","declarations":[{"id":declaration,"project":p.native,"name":name,"domain":d.key,"result":returns,"definition":field.location,"doc":field.doc,"identity":record["identity"]==true,
            "application":{"value":native,"domain":d.row,"internal":internal,"formula":false,"identity":record["identity"]==true,"source_type":{"tag":"plan","id":d.plan},"graph":{"version":1,"arena":true,"plans":[{"id":d.plan,"tag":"model","identity":d.identity}],"source":{"tag":"unit"}}}}]}),
        )?;
        crate::context::with(|c| {
            if let Some(previous) = c
                .store
                .cell_name(&d.cell.0, name)?
                .filter(|binding| binding.cell != cell)
            {
                let previous = handle("cell-field-declaration", &previous.cell)?;
                c.store.recomputed_replacement(previous)?;
            }
            Ok::<(), CoreError>(())
        })?;
        bind_declaration(
            &mut self.declaration_bindings,
            &d.cell.0,
            name,
            &cell,
            facade,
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
        self.pending_projects.insert(project.into());
        Ok(())
    }
}
