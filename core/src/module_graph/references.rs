//! Transient syntax addresses and persistent facade references.
use super::*;
pub(crate) fn resolve(value: &Value) -> Result<Value> {
    crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        graph.flush()?;
        let result = graph.resolve(value)?;
        if let (Some(reference), Some(id)) = (value.as_str(), result.as_u64()) {
            graph.projections.insert(id, reference.into());
        }
        Ok(result)
    })
}
pub(crate) fn check_references(references: &[Value]) -> Result<()> {
    crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        graph.flush()?;
        for reference in references.iter().filter_map(Value::as_str) {
            if let Some(id) = graph.values.get(reference).and_then(Value::as_u64) {
                if let Some(message) = graph.error_message(id)? {
                    return Err(message.into());
                }
            }
        }
        Ok(())
    })
}
impl Graph {
    pub(super) fn returned_reference(&self,reference:&Value)->Result<crate::storage::CellInput> {
        use crate::{storage::{CellInput,CellNameKey},semantic_plan::{values::StaticType,Type,identity::BaseIdentity}};
        if let Some(key)=reference.get("$typeql_name") {return Ok(CellInput::Name(serde_json::from_value(key.clone()).map_err(|e|CoreError::Invalid(e.to_string()))?));}
        // Capturing a return is construction: an anonymous type key must have
        // its ordinary owned result before module metadata can retain it.
        let resolved=self.resolve(reference)?;
        let cell=if let Some(key)=resolved.as_str() {self.type_cell(key)?}else{self.reference_identity(reference)?};
        if let Some(id)=resolved.as_u64() {
            let spec=crate::context::with(|c|c.store.read_definition(id))?;
            if let Some(key)=spec.get("name_reference").filter(|key|key.is_object()) {return Ok(CellInput::Name(serde_json::from_value(key.clone()).map_err(|e|CoreError::Invalid(e.to_string()))?));}
        }
        if let StaticType::Set(Type::Base(BaseIdentity::Declared(declaration)))=crate::context::with(|c|c.store.cell_result_required(&cell))?.r#type {
            let key=CellNameKey{domain:None,namespace:declaration.namespace,name:declaration.name};
            if crate::context::with(|c|c.store.cell_name(&key.namespace,&key.storage_name()))?.is_some_and(|binding|binding.cell==cell) {return Ok(CellInput::Name(key));}
        }
        Ok(CellInput::Cell(cell))
    }

    /// References diagnose the immutable operation result, including transient views.
    fn error_message(&self, id: u64) -> Result<Option<String>> {
        let Some(cell) = self.cells.get(&id) else { return Ok(None); };
        Ok(match crate::context::with(|c| c.store.cell_result_required(cell))?.value {
            crate::semantic_plan::values::Value::Error(cause) => Some(cause),
            _ => None,
        })
    }
    pub(crate) fn type_cell(&self, key: &str) -> Result<CellId> {
        type_cell(key, &self.named_types)
    }
    pub(super) fn legacy_symbol(&mut self, proposed: &str, project: &Value) -> String {
        // SQL spelling is a retained presentation choice. The counter is never
        // an input of a formula cell, type hash, name binding or cache key.
        let Some(p) = self
            .projects
            .values_mut()
            .find(|p| Some(p.native) == project.as_u64())
        else {
            return proposed.into();
        };
        if let Some((head, tail)) = proposed.split_once('_') {
            if head
                .strip_prefix('m')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                p.display_sequence += 1;
                return format!("m{}_{}", p.display_sequence, tail);
            }
        }
        if let Some((head, tail)) = proposed.rsplit_once("_d") {
            if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
                p.display_sequence += 1;
                return format!("{head}_d{}", p.display_sequence);
            }
        }
        proposed.into()
    }
    pub(super) fn resolve(&self, value: &Value) -> Result<Value> {
        match value {
            Value::String(key) if key.starts_with("@typeql:") => {
                let root = key
                    .strip_suffix(":native")
                    .or_else(|| key.strip_suffix(":type"))
                    .unwrap_or(key);
                if let Some(value) = self.values.get(key) {
                    return Ok(value.clone());
                }
                if let Some(id) = self.values.get(root).and_then(Value::as_u64) {
                    if let Some(message) = self.error_message(id)? {
                        return Err(message.into());
                    }
                }
                self.values
                    .get(key)
                    .cloned()
                    .ok_or_else(|| format!("unresolved graph reference {key}").into())
            }
            Value::Array(values) => values
                .iter()
                .map(|v| self.resolve(v))
                .collect::<Result<Vec<_>>>()
                .map(Value::Array),
            Value::Object(values) => {
                if let Some(binding)=values.get("$typeql_name") {
                    let key:crate::storage::CellNameKey=serde_json::from_value(binding.clone()).map_err(|e|CoreError::Invalid(e.to_string()))?;
                    let binding=crate::context::with(|c|c.store.cell_name(&key.namespace,&key.storage_name()))?.ok_or_else(||CoreError::Invalid(format!("no namespace export {}.{}",key.namespace,key.name)))?;
                    let completed=crate::context::with(|c|c.store.cell_result_required(&binding.cell))?;
                    return match completed.r#type {crate::semantic_plan::values::StaticType::Set(dtype)=>crate::context::with_sets(|sets|Ok(json!(dtype.restore(sets)?))),_=>Err("namespace type reference is not a dimension".into())};
                }
                if values.contains_key("$typeql_set") {
                    crate::context::with_sets(|e| {
                        for node in values
                            .get("nodes")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                        {
                            e.insert(
                                serde_json::from_value(node.clone())
                                    .map_err(|e| CoreError::Invalid(e.to_string()))?,
                            )?;
                        }
                        Ok(())
                    })?;
                }
                let mut out = serde_json::Map::new();
                for (key, value) in values {
                    let key = if key.starts_with("@typeql:") {
                        self.resolve(&json!(key))?.to_string()
                    } else {
                        key.clone()
                    };
                    out.insert(key, self.resolve(value)?);
                }
                if out.contains_key("$typeql_set") {
                    crate::set_requests::type_expression(&Value::Object(out))
                } else {
                    Ok(Value::Object(out))
                }
            }
            _ => Ok(value.clone()),
        }
    }
    pub(super) fn reference_view(&mut self, record: &Value) -> Result<()> {
        let project = self.projects.get("").map(|p| p.facade);
        let token = text(&record["ref"])?;
        let (id, body) = if record["kind"] == "metric_view" {
            let native = self.resolve(&record["native"])?;
            (
                handle("legacy-metric-view", &native)?,
                json!({"kind":"Metric","native_id":native,"project":project}),
            )
        } else {
            let members = self.resolve(&record["members"])?;
            (
                handle("reference-group", &members)?,
                json!({"kind":"Group","members":members}),
            )
        };
        definition(id, body)?;
        self.values.insert(token.into(), json!(id));
        Ok(())
    }
}
