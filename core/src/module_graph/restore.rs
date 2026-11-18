//! Reattach persisted name roots to the record executor. This reads the saved
//! projections; it does not rerun declaration constructors or change cell IDs.
use super::*;
fn map<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T> {
    serde_json::from_value(value.clone()).map_err(|e| CoreError::Storage(e.to_string()))
}
impl Graph {
    pub(crate) fn restore(&mut self, record: &Value) -> Result<()> {
        let token = text(&record["ref"])?;
        let id = integer(&record["id"])?;
        let spec = &record["spec"];
        match spec["kind"].as_str().unwrap_or("") {
            "Project" => {
                let existing = self
                    .projects
                    .iter()
                    .find_map(|(key, p)| (p.facade == id).then(|| key.clone()));
                let mut p = if let Some(key) = existing {
                    self.projects.remove(&key).unwrap()
                } else {
                    Project {
                        display_sequence: 0,
                        native: integer(&spec["native_id"])?,
                        facade: id,
                        name: text(&spec["name"])?.into(),
                        dialect: text(&spec["dialect"])?.into(),
                        dimensions: BTreeMap::new(),
                        namespaces: BTreeMap::new(),
                        namespace_order: map(&spec["namespace_order"])?,
                        namespace_facades: map(&spec["namespaces"])?,
                    }
                };
                if p.namespaces.is_empty() {
                    for facade in p.namespace_facades.values() {
                        let spec = crate::context::with(|c| c.store.read_definition(*facade))?;
                        p.namespaces.insert(format!("restored:{facade}"), Namespace {
                            native:integer(&spec["native_id"])?,facade:*facade,name:text(&spec["name"])?.into(),
                            members:map(&spec["members"])?,definitions:map(&spec["definitions"])?,imports:map(&spec["imports"])?,
                            presentation:json!({"title":spec["title"],"description":spec["description"],"layer":spec["layer"]}),
                        });
                    }
                }
                for (scope, _, name) in crate::context::with(|c| c.store.cell_names())? {
                    if let (Some(facade), Some(bindings)) = (
                        name.metadata["facade"].as_u64(),
                        name.metadata["bindings"].as_array(),
                    ) {
                        self.declaration_bindings
                            .entry(facade)
                            .or_insert_with(|| bindings.clone());
                    }
                    let key = if scope == "@sdk" { "key" } else { "type" };
                    if let Some(key) = name.metadata[key].as_str() {
                        self.named_types.insert(key.into(), name.cell);
                        if let Some(facade) = name.metadata["facade"].as_u64() {
                            self.type_facades.insert(key.into(), facade);
                        }
                    }
                }
                self.values
                    .insert(format!("{token}:native"), json!(p.native));
                self.projects.insert(String::new(), p);
            }
            "Namespace" => {
                let p = self
                    .projects
                    .get_mut(text(&record["project"])?)
                    .ok_or("unknown restored namespace project")?;
                if let Some(key) = p
                    .namespaces
                    .iter()
                    .find_map(|(key, ns)| (ns.facade == id).then(|| key.clone()))
                {
                    let ns = p.namespaces.remove(&key).unwrap();
                    p.namespaces.insert(token.into(), ns);
                } else {
                    p.namespaces.insert(token.into(),Namespace {
                        native:integer(&spec["native_id"])?,facade:id,name:text(&spec["name"])?.into(),
                        members:map(&spec["members"])?,definitions:map(&spec["definitions"])?,imports:map(&spec["imports"])?,
                        presentation:json!({"title":spec["title"],"description":spec["description"],"layer":spec["layer"]}),
                    });
                }
                self.values
                    .insert(format!("{token}:native"), spec["native_id"].clone());
            }
            "Group" | "PhysicalSource" => {}
            "Dimension" | "Expression" | "Metric" | "Error" if spec["cell"].is_string() => {
                let cell = CellId(text(&spec["cell"])?.into());
                self.cells.insert(id, cell);
                if spec["kind"] == "Error" {
                    self.values.remove(&format!("{token}:native"));
                    self.values.remove(&format!("{token}:type"));
                } else if spec["kind"] == "Dimension" {
                    self.values
                        .insert(format!("{token}:type"), spec["key"].clone());
                } else if spec["kind"] == "Expression" {
                    self.values.insert(
                        format!("{token}:native"),
                        spec["syntax"]["native_id"].clone(),
                    );
                } else {
                    self.values
                        .insert(format!("{token}:native"), spec["native_id"].clone());
                }
            }
            kind => return Err(format!("cannot restore module record {kind}").into()),
        }
        if spec["kind"]=="Dimension" && spec["owner"]["value"].is_u64() {
            if let Some(cell)=spec["cell"].as_str() {
                if crate::context::with(|c|c.store.cell_formula(&CellId(cell.into())))?.is_some_and(|formula|formula.operation=="dimension")
                    && self.projects.get("").is_some_and(|project|!project.dimensions.contains_key(cell)) {
                    self.editable_saved_domain("",id,cell)?;
                }
            }
        }
        self.values.insert(token.into(), json!(id));
        self.projections.insert(id, token.into());
        Ok(())
    }
}
