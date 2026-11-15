//! Reconstruct the mutable builder view from saved cells and current names.
//! Constructors are not replayed when a cached declaration is extended.
use super::formulas::read;
use super::*;

impl Graph {
    pub(super) fn editable_domain(&mut self, project: &str, reference: &str) -> Result<String> {
        let domain = self.dimension_reference(reference)?;
        let owner = self.projects.get(project).ok_or("unknown project")?;
        if owner.dimensions.contains_key(&domain) {
            return Ok(domain);
        }
        let facade = integer(
            self.values
                .get(reference)
                .ok_or("unknown dimension reference")?,
        )?;
        self.editable_saved_domain(project, facade, &domain)
    }
    pub(super) fn editable_saved_domain(
        &mut self,
        project: &str,
        facade: u64,
        domain: &str,
    ) -> Result<String> {
        let spec = read(facade)?;
        let row = read(integer(&spec["owner"]["value"])?)?;
        let raw = integer(&row["native_id"])?;
        let metric = crate::catalog::metric_data(raw)?;
        let plan_id = metric.plan.ok_or("saved dimension has no source plan")?;
        let plan = crate::context::with(|c| c.catalog.borrow().plans.get(&plan_id))?
            .ok_or("missing saved dimension plan")?;
        let members = crate::context::with(|c| c.store.cell_members(domain))?;
        let mut fields = BTreeMap::new();
        let mut constraints = Vec::new();
        for (name, binding) in members {
            if name == "*" {
                let composition = crate::context::with(|c| c.store.cell_formula(&binding.cell))?
                    .ok_or("missing saved composition")?;
                for input in composition.inputs {
                    let crate::storage::CellInput::Cell(input) = input else {
                        continue;
                    };
                    if crate::context::with(|c| c.store.cell_formula(&input))?
                        .is_some_and(|formula| formula.operation == "variants")
                    {
                        constraints.push(input);
                    }
                }
                continue;
            }
            let formula = crate::context::with(|c| c.store.cell_formula(&binding.cell))?
                .ok_or("missing saved member formula")?;
            if !matches!(
                formula.operation.as_str(),
                "identity-field" | "identity-representation" | "source-field"
            ) {
                continue;
            }
            let id = self.declaration_view(&crate::storage::CellNameKey{namespace:domain.into(),name:name.clone()},&binding)?;
            let member = read(id)?;
            let syntax = &member["syntax"];
            let result = crate::context::with(|c| c.store.cell_result_required(&binding.cell))?;
            fields.insert(
                format!("{name}:{}", binding.cell.0),
                Field {
                    name,
                    cell: binding.cell,
                    facade: id,
                    native: integer(&syntax["value"])?,
                    internal: text(&syntax["internal"])?.into(),
                    returns: text(&read(integer(&syntax["dtype"])?)?["key"])?.into(),
                    dtype: integer(&syntax["dtype"])?,
                    doc: syntax["doc"].clone(),
                    unique: syntax["inverse"] == true,
                    identity: syntax["identity"] == true,
                    imported: syntax["imported"] == true,
                    unused: matches!(result.value,crate::semantic_plan::values::Value::Metric(plan) if plan.properties.unused),
                    location: syntax["definition"].clone(),
                },
            );
        }
        self.projects.get_mut(project).unwrap().dimensions.insert(
            domain.to_owned(),
            Dimension {
                name: text(&spec["name"])?.into(),
                doc: spec["description"].clone(),
                source_name: plan.name,
                key: text(&spec["key"])?.into(),
                cell: CellId(domain.to_owned()),
                facade,
                plan: plan_id,
                row: raw,
                identity: plan.identity,
                alias: spec["alias"] == true,
                parent: spec["owner"]["declared_parent"].as_u64(),
                row_fields: spec["owner"]["row_fields"] == true,
                representation: integer(&spec["owner"]["representation"])?,
                row_type: metric.dtype.clone(),
                location: spec["definition"].clone(),
                fields,
                variants: plan.variants,
                constraints,
            },
        );
        Ok(domain.to_owned())
    }
    pub(super) fn refresh_compositions(&mut self, facades: &[u64]) -> Result<()> {
        for &facade in facades {
            let spec = read(facade)?;
            let domain = text(&spec["cell"])?;
            let Some(composition) = crate::context::with(|c| c.store.cell_name(domain, "*"))?
            else {
                // A new publication starts with no names. Work queued for a
                // declaration omitted from that publication has no projection.
                continue;
            };
            let row = read(integer(&spec["owner"]["value"])?)?;
            if row["cell"].as_str() == Some(composition.cell.0.as_str()) {
                continue;
            }
            if !self.projects.contains_key("") {
                let project = integer(&spec["owner"]["project"])?;
                self.restore(&json!({"kind":"restore","ref":"@typeql:restored-project","id":project,"spec":read(project)?}))?;
            }
            self.projects
                .get_mut("")
                .ok_or("missing composition project")?
                .dimensions
                .remove(domain);
            self.editable_saved_domain("", facade, domain)?;
            let null = self.semantics()?["null"]
                .as_str()
                .ok_or("missing null type")?
                .to_owned();
            self.finish_dimension("", domain, &null)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "step 5: retire mutable native project publication and queued composition projections"]
    fn a_new_publication_omits_old_dimensions_with_queued_projection_work() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        engine.request(crate::module_graph::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number","primitive":"number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}],
                "builtins":[{"key":"number","name":"Number"},{"key":"null","name":"Null"},{"key":"record","name":"Record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Omitted","representation":"number","record_type":"record","null":"null"}
        ]}))).unwrap();
        engine
            .request(json!({"operation":"module_graph","method":"names_begin"}))
            .unwrap();
        engine
            .request(json!({"operation":"module_graph","method":"names_finish"}))
            .unwrap();
        let project = engine
            .request(json!({"operation":"module_graph","method":"resolve","value":"@typeql:p"}))
            .unwrap();
        let view = engine
            .request(json!({"operation":"storage","method":"definition_get","id":project}))
            .unwrap();
        assert_eq!(view["models"], json!({}));
        assert_eq!(view["declarations"], json!({}));
        engine.command("commit").unwrap();
    }
    #[test]
    #[ignore = "step 5: retire cold native facade reconstruction; saved field extension has no owned constructor yet"]
    fn a_cold_saved_dimension_accepts_members_without_replaying_its_constructor() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        engine.request(crate::module_graph::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number","primitive":"number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}],
                "builtins":[{"key":"number","name":"Number"},{"key":"null","name":"Null"},{"key":"record","name":"Record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"SavedRow","representation":"number","record_type":"record","null":"null"},
            {"kind":"field","ref":"@typeql:alpha","project":"@typeql:p","domain":"@typeql:d","name":"alpha","returns":"number","null":"null","lowered":true,"unique":true,"unused":true,"doc":"retained"}
        ]}))).unwrap();
        let resolve = |reference| {
            engine
                .request(json!({"operation":"module_graph","method":"resolve","value":reference}))
                .unwrap()
        };
        let project = resolve("@typeql:p");
        let dimension = resolve("@typeql:d");
        let alpha = resolve("@typeql:alpha");
        let get = |id| {
            engine
                .request(json!({"operation":"storage","method":"definition_get","id":id}))
                .unwrap()
        };
        let project_spec = get(project.clone());
        let original = get(dimension.clone());
        let alpha_spec = get(alpha.clone());
        engine.command("commit").unwrap();
        let mut reader = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            engine.0.store.clone(),
        )));
        reader.command("begin").unwrap();
        reader
            .request(json!({"operation":"catalog","method":"restore"}))
            .unwrap();
        reader.request(crate::module_graph::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"restore","ref":"@typeql:saved-p","id":project,"spec":project_spec},
            {"kind":"restore","ref":"@typeql:saved-d","id":dimension,"spec":original},
            {"kind":"field","ref":"@typeql:beta","project":"@typeql:saved-p","domain":"@typeql:saved-d","name":"beta","returns":"number","null":"null","lowered":true}
        ]}))).unwrap();
        reader
            .request(json!({"operation":"module_graph","method":"validate"}))
            .unwrap();
        let updated = reader
            .request(json!({"operation":"storage","method":"definition_get","id":dimension}))
            .unwrap();
        assert_eq!(updated["cell"], original["cell"]);
        let properties = updated["metadata"]["properties"].as_object().unwrap();
        let alpha_key = text(&alpha_spec["syntax"]["internal"]).unwrap();
        assert_eq!(
            properties[alpha_key],
            original["metadata"]["properties"][alpha_key]
        );
        assert_eq!(properties.len(), 2);
        assert_eq!(updated["owner"]["declared_fields"]["alpha"], true);
        assert_eq!(updated["owner"]["declared_fields"]["beta"], true);
        assert!(updated["owner"]["declared_fields"].get(alpha_key).is_none());
        let restored = reader
            .request(json!({"operation":"storage","method":"definition_get","id":alpha}))
            .unwrap();
        assert_eq!(restored["cell"], alpha_spec["cell"]);
        assert_eq!(restored["syntax"]["value"], alpha_spec["syntax"]["value"]);
    }
}
