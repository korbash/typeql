//! Lexical bindings are metadata; resolution remains in lookup::evaluate.
use super::*;
impl Graph {
    pub(super) fn lexical_candidates(
        &self,
        record: &Value,
        receiver: &Expression,
    ) -> Result<Vec<Value>> {
        fn collect(
            id: u64,
            origin: &str,
            wanted: Option<&str>,
            out: &mut BTreeMap<u64, Value>,
            visited: &mut std::collections::BTreeSet<u64>,
        ) -> Result<()> {
            if !visited.insert(id) {
                return Ok(());
            }
            let Ok(value) = read(id) else {
                return Ok(());
            };
            match value["kind"].as_str() {
                Some("Expression")
                    if value["syntax"]["declaration"] == true
                        && wanted.is_none_or(|name| value["syntax"]["name"] == name) =>
                {
                    out.insert(
                        id,
                        json!({"facade":id,"origin":origin,"syntax":value["syntax"]}),
                    );
                }
                Some("Dimension") => {
                    let members = crate::context::with(|c| {
                        c.store.evaluate(
                            &json!({"method":"definition_catalog","scope":id,"name":wanted}),
                        )
                    })?;
                    for member in members
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_u64)
                    {
                        if member != id {
                            collect(member, "import", wanted, out, visited)?;
                        }
                    }
                }
                Some("Group" | "Namespace") => {
                    for member in value["members"]
                        .as_object()
                        .into_iter()
                        .flat_map(|m| m.values())
                        .filter_map(Value::as_u64)
                    {
                        collect(member, "import", wanted, out, visited)?;
                    }
                }
                _ => (),
            }
            Ok(())
        }
        let wanted = record["name"]
            .as_str()
            .map(|name| name.rsplit('.').next().unwrap());
        let mut candidates = BTreeMap::new();
        let mut visited = std::collections::BTreeSet::new();
        let mut imported_paths = std::collections::BTreeSet::new();
        for entry in record["scope"]["values"].as_array().into_iter().flatten() {
            if entry.get("namespace_rank").is_some() {
                continue;
            }
            let Ok(reference) = self.resolve(&entry["reference"]) else {
                continue;
            };
            let id = integer(&reference)?;
            if self
                .expressions
                .get(&id)
                .is_some_and(|value| value.method.is_some() || value.namespace.is_some())
            {
                continue;
            }
            let Ok(value) = read(id) else {
                continue;
            };
            if let Some(path) = value["definition"]["path"]
                .as_str()
                .or_else(|| value["syntax"]["definition"]["path"].as_str())
            {
                if record["scope"]["path"] != path {
                    imported_paths.insert(path.to_owned());
                }
            }
            collect(
                id,
                entry["origin"].as_str().unwrap_or("outer"),
                wanted,
                &mut candidates,
                &mut visited,
            )?;
        }
        collect(
            receiver.facade,
            "import",
            wanted,
            &mut candidates,
            &mut visited,
        )?;
        if let Some(wanted) = wanted.filter(|_| receiver.dimension) {
            if let Some(binding) =
                crate::context::with(|c| c.store.cell_name(&receiver.cell.0, wanted))?
            {
                let identity_alias = crate::context::with(|c| c.store.cell_formula(&binding.cell))?
                    .is_some_and(|formula| formula.operation == "identity-representation");
                if identity_alias {
                    if let Some(facade) = binding.metadata["facade"].as_u64() {
                        collect(
                            facade,
                            "import",
                            Some(wanted),
                            &mut candidates,
                            &mut visited,
                        )?;
                    }
                }
            }
        }
        for path in imported_paths {
            let rows = crate::context::with(|c| {
                c.store.evaluate(
                    &json!({"method":"declarations_get","path":path,"name":record["name"]}),
                )
            })?;
            for facade in rows
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
            {
                let value = read(facade)?;
                let syntax = &value["syntax"];
                if syntax["definition"]["main"] == true
                    && syntax["definition"]["scope_id"]
                        .as_u64()
                        .is_none_or(|id| id == 0)
                {
                    candidates.entry(facade).or_insert_with(
                        || json!({"facade":facade,"origin":"import","syntax":syntax}),
                    );
                }
            }
        }
        let indexed = if record["scope"]["path"].is_string() {
            crate::context::with(|c| {
                c.store.evaluate(&json!({"method":"declarations_get","path":record["scope"]["path"],"name":record["name"]}))
            })?
        } else {
            json!([])
        };
        let mut ancestors = std::collections::BTreeSet::new();
        let mut scope = record["scope"]["scope_id"].as_u64().or_else(|| {
            let line = record["scope"]["line"].as_u64()?;
            record["scope"]["scopes"]
                .as_array()?
                .iter()
                .filter(|scope| {
                    scope["start_line"]
                        .as_u64()
                        .is_some_and(|start| start <= line)
                        && scope["end_line"].as_u64().is_some_and(|end| line <= end)
                })
                .min_by_key(|scope| {
                    scope["end_byte"]
                        .as_u64()
                        .unwrap_or(u64::MAX)
                        .saturating_sub(scope["start_byte"].as_u64().unwrap_or(0))
                })
                .and_then(|scope| scope["id"].as_u64())
        });
        while let Some(id) = scope {
            if !ancestors.insert(id) {
                break;
            }
            scope = record["scope"]["scopes"][id as usize]["parent"].as_u64();
        }
        let mut indexed_bindings = Vec::new();
        let mut indexed_facades = std::collections::BTreeSet::new();
        for facade in indexed
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
        {
            let value = read(facade)?;
            let base = &value["syntax"];
            let bindings = self
                .declaration_bindings
                .get(&facade)
                .cloned()
                .unwrap_or_else(|| {
                    vec![json!({"definition":base["definition"],"doc":base["doc"]})]
                });
            for binding in bindings {
                let mut syntax = base.clone();
                syntax["definition"] = binding["definition"].clone();
                syntax["doc"] = binding["doc"].clone();
                let d = &syntax["definition"];
                let scope = &record["scope"];
                if (d["scope_id"]
                    .as_u64()
                    .is_none_or(|id| ancestors.contains(&id)))
                    && d["path"] == scope["path"]
                    && d["line"].as_u64().unwrap_or(0) <= scope["line"].as_u64().unwrap_or(0)
                    && (d["main"] == true
                        || scope["first"].is_null()
                        || d["first"].as_u64().unwrap_or(0) <= scope["first"].as_u64().unwrap_or(0)
                            && d["last"].as_u64().unwrap_or(0)
                                >= scope["last"].as_u64().unwrap_or(0))
                {
                    indexed_facades.insert(facade);
                    indexed_bindings.push(json!({"facade":facade,"reference":binding["reference"],"origin":"outer","syntax":syntax}));
                }
            }
        }
        candidates.retain(|facade, _| !indexed_facades.contains(facade));
        let mut inventory = candidates.into_values().collect::<Vec<_>>();
        inventory.extend(indexed_bindings);
        // Several lexical bindings may name the same immutable formula. Their
        // declaration metadata and lookup ranks remain distinct; neither the
        // binding's position nor its transport address enters the formula ID.
        let mut aliases = Vec::new();
        let mut alias_references = std::collections::BTreeSet::new();
        for entry in record["scope"]["values"].as_array().into_iter().flatten() {
            let Some(reference) = entry["reference"].as_str() else {
                continue;
            };
            if !entry["definition"].is_object() || !alias_references.insert(reference) {
                continue;
            }
            let Ok(value) = self.resolve(&entry["reference"]) else {
                continue;
            };
            let Some(facade) = value.as_u64() else {
                continue;
            };
            let mut syntax = read(facade)?["syntax"].clone();
            if syntax["declaration"] != true {
                continue;
            }
            syntax["definition"] = entry["definition"].clone();
            aliases.push(json!({"facade":facade,"reference":reference,"syntax":syntax,"origin":entry["origin"]}));
        }
        inventory.retain(|entry| {
            !aliases.iter().any(|alias| {
                alias["facade"] == entry["facade"]
                    && alias["syntax"]["definition"] == entry["syntax"]["definition"]
            })
        });
        inventory.extend(aliases);
        let selected = record["scope"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry.get("namespace_rank").is_some())
            .collect::<Vec<_>>();
        if !selected.is_empty() {
            inventory.retain(|row| row["selected_import"] != true);
            let index = crate::namespaces::evaluate(
                &json!({"method":"project_index","project":receiver.project}),
            )?;
            for entry in selected {
                let namespace = read(integer(&self.resolve(&entry["reference"])?)?)?;
                let namespace = text(&namespace["name"])?;
                for imported in index["scoped"][namespace].as_array().into_iter().flatten() {
                    let facade = integer(&imported["value"])?;
                    let mut syntax = read(facade)?["syntax"].clone();
                    if syntax["declaration"] != true {
                        continue;
                    }
                    syntax["name"] = imported["name"].clone();
                    inventory.push(json!({"facade":facade,"syntax":syntax,"origin":"import","selected_import":true,"namespace":namespace,
                        "namespace_rank":entry["namespace_rank"],"export_path":imported["path"],"semantic_id":imported["semantic_id"]}));
                }
            }
        }
        inventory.retain(|row| wanted.is_none_or(|name| row["syntax"]["name"] == name));
        let mut out = Vec::new();
        let owner = if receiver.dimension {
            Some(receiver.facade)
        } else {
            receiver.source
        }
        .map(read)
        .transpose()?
        .unwrap_or(Value::Null);
        let local_members = owner["owner"]["catalog"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|_| owner["owner"]["view"] != true || owner["owner"]["row_fields"] == true)
            .filter_map(Value::as_u64)
            .collect::<std::collections::BTreeSet<_>>();
        for (index, value) in inventory.into_iter().enumerate() {
            let syntax = &value["syntax"];
            let lifted = owner["owner"]["lifted_fields"][text(&syntax["name"])?]
                .as_u64()
                .map(read)
                .transpose()?;
            let lifted_native = lifted
                .as_ref()
                .and_then(|v| v["syntax"]["native_id"].as_u64());
            let definition = &syntax["definition"];
            let origin = value["origin"].as_str().unwrap_or("import");
            let mut scope = definition["scope_id"].as_u64();
            let mut depth = 0;
            while let Some(current) = scope {
                scope = record["scope"]["scopes"][current as usize]["parent"].as_u64();
                if scope.is_some() {
                    depth += 1;
                }
            }
            out.push(json!({"id":index+1,"facade":value["facade"],"declaration":syntax["native_id"],"name":syntax["name"],"origin":origin,
                "namespace_rank":value["namespace_rank"].as_u64().unwrap_or(0),"selected_import":value["selected_import"]==true,
                "namespace":value["namespace"].as_str().unwrap_or(""),"export_path":value["export_path"].as_str().unwrap_or(""),"semantic_id":value["semantic_id"].as_str().unwrap_or(""),
                "reference":value["reference"],"scope_identity":index+1,"declaration_path":definition["path"],"scope_depth":depth,
                "domain":key(integer(&syntax["domain"])?)?,"result":key(integer(&syntax["dtype"])?)?,"identity":syntax["identity"],"result_local":syntax["result_local"]==true,
                "catalog_member":local_members.contains(&integer(&value["facade"])?),"lifted":lifted_native.is_some() && lifted_native==syntax["native_id"].as_u64(),
                "visibility":{"name":syntax["name"],"imported":owner["owner"]["imported_fields"],"masked":owner["owner"]["masked_fields"],"result_local":syntax["result_local"]==true,"catalog_members":local_members.contains(&integer(&value["facade"])? )},"eligible":true}));
        }
        let scope_rows=out.iter().map(|v|json!({"id":v["id"],"identity":v["scope_identity"],"origin":v["origin"],"declaration_path":v["declaration_path"],"scope_depth":v["scope_depth"],"selected_import":v["selected_import"]})).collect::<Vec<_>>();
        let selected = record["scope"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry.get("namespace_rank").is_some());
        let ranked = crate::scope::candidates(
            &json!({"path":record["scope"]["path"],"candidates":scope_rows,"selected_namespaces":selected}),
        )?;
        ranked
            .as_array()
            .ok_or("invalid ranked candidates")?
            .iter()
            .map(|ranked| {
                let mut row = out[integer(&ranked["id"])? as usize - 1].clone();
                row["rank"] = ranked["rank"].clone();
                row["origin"] = ranked["origin"].clone();
                Ok(row)
            })
            .collect()
    }
}
