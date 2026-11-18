//! Exact-domain metric publications lower scoped declarations to immutable cells.
use super::*;
use crate::lua_boundary::{DimensionInput, FieldPublication, FormulaPublication, MetricPublication};
use crate::semantic_plan::identity::MetricDeclKey;
use crate::storage::{CellInput, CellNameKey};

impl Graph {
    pub(super) fn publish_field(&mut self, field: FieldPublication, foreign: bool) -> Result<()> {
        self.publish_metric(field.declaration, foreign, true, |graph, key, domain| {
            if let Some(sets) = field.sets {
                crate::context::with_sets(|engine| {
                    for node in sets.nodes { engine.insert(node)?; }
                    Ok(())
                })?;
            }
            let mut result = graph.declaration_operand(field.returns, true)?;
            if field.nullable { result = graph.nullable_type_input(result)?; }
            let operation = if field.identity { "identity-field" } else if field.inverse_alias { "identity-representation" } else { "source-field" };
            Ok(CellFormula {
                operation: operation.into(),
                inputs: vec![CellInput::Cell(domain), CellInput::Cell(result)],
                literals: json!({"declaration":key,"column":key.name,"unique":field.unique,"unused":field.unused}),
            })
        })
    }

    pub(super) fn publish_formula(&mut self, formula: FormulaPublication, foreign: bool) -> Result<()> {
        self.publish_metric(formula.declaration, foreign, false, |graph, _, domain| {
            let body = match formula.formula.reference {
                DimensionInput::Address(key) if !key.starts_with("@typeql:") => type_cell_id(&key, &graph.named_types)?,
                reference => graph.declaration_operand(reference, false)?,
            };
            let mut inputs = vec![CellInput::Cell(domain), CellInput::Cell(body)];
            if let Some(returns) = formula.returns {
                inputs.push(CellInput::Cell(graph.declaration_operand(returns, true)?));
            }
            let mut literals = json!({"unique":formula.unique});
            if formula.cube_measure { literals["cube_measure"] = json!(true); }
            Ok(CellFormula { operation: "formula".into(), inputs, literals })
        })
    }

    fn publish_metric(
        &mut self,
        declaration: MetricPublication,
        foreign: bool,
        explicit_doc: bool,
        build: impl FnOnce(&Self, &MetricDeclKey, CellId) -> Result<CellFormula>,
    ) -> Result<()> {
        let MetricPublication { reference, namespace, name, domain, doc, location, access_path } = declaration;
        let location = json!(location);
        let doc = json!(doc);
        let mut related = Value::Null;
        let publish = || -> Result<_> {
            if foreign { return Err("value belongs to another project".into()); }
            let namespace = match namespace {
                Some(namespace) => namespace,
                None => self.default_metric_namespace(access_path.as_deref().or(location["path"].as_str()).unwrap_or(""))?,
            };
            let domain = self.declaration_operand(domain, false)?;
            let owner = crate::context::with(|c| c.store.cell_dimension_domain(&domain))?
                .ok_or("metric domain must be a dimension")?;
            let key = MetricDeclKey { namespace, name: name.clone(), domain: owner.key()? };
            if let Err(error) = crate::context::with(|c| c.store.cell_check_metric_declaration(&key, &domain)) {
                if matches!(&error, CoreError::Invalid(cause) if cause.starts_with("duplicate metric domain ") || cause.starts_with("duplicate export ")) {
                    if let Some(previous) = crate::context::with(|c| c.store.cell_equal_metric_candidate(&key, &domain))? {
                        related = json!([previous.metadata["definition"],location]);
                    }
                }
                return Err(error);
            }
            let cell = complete_at(build(self, &key, domain)?, &location, &Value::Null, None, &name)?;
            crate::context::with(|c| {
                let mut metadata = json!({
                    "kind":"metric-declaration","declaration_ref":reference,"definition":location,
                    "doc":c.store.name_documentation(&location,&doc)?,
                });
                if explicit_doc { metadata["explicit_doc"] = doc.clone(); }
                c.store.cell_bind(&key.namespace, &key.storage_name(), &CellName {source: None, cell: cell.clone(), metadata})
            })?;
            self.validate_family_at(&location, &Value::Null, None, &name, &key.namespace, &name)?;
            let view = self.cell_view(&cell, Some(&key.name_key()))?;
            Ok((view, cell))
        };
        let (view, cell) = match publish() {
            Ok(result) => result,
            Err(CoreError::Invalid(cause)) => {
                let cell = complete_at(CellFormula { operation: "error".into(), inputs: vec![], literals: json!(cause) },
                    &location, &related, None, &name)?;
                (self.cell_view(&cell, None)?, cell)
            }
            Err(error) => return Err(error),
        };
        self.cells.insert(view, cell);
        self.values.insert(reference.clone(), AddressValue::Handle(view));
        self.projections.insert(view, reference);
        Ok(())
    }

    fn default_metric_namespace(&self, path: &str) -> Result<String> {
        crate::context::with(|c| {
            let path = c.store.canonical_file_path(path);
            let key = CellNameKey { domain: None, namespace: "@project/default-namespaces".into(), name: path };
            let binding = c.store.cell_name(&key.namespace, &key.name)?.filter(|binding| {
                !c.store.saved_name_context().is_some_and(|(owner, _)| {
                    binding.metadata["declared_by"] == owner && c.store.cell_declaration_retiring(&owner, &key)
                })
            });
            binding.and_then(|binding| binding.metadata["namespace"].as_str().map(str::to_owned))
                .ok_or_else(|| "metric publication requires set_default_namespace or with_namespace".into())
        })
    }
}
