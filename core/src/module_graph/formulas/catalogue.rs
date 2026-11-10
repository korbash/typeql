//! Native member catalogue for inspection and completion.
use super::*;
impl Graph {
    fn interface_receiver(&self, request: &Value) -> Result<Expression> {
        if request.get("receiver_type").is_none() {
            return self.expression(&request["receiver"]);
        }
        let dtype = text(&self.resolve(&request["receiver_type"])?)?.to_owned();
        let project = integer(&request["project"])?;
        let semantics = self.semantics(project)?;
        let formula = json!({"tag":"parameter","name":"inspection"});
        let metric = crate::metric_create::create(
            &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},
            "expression":formula,"formula":formula}),
            crate::metric_create::Draft {
                project_id: Some(integer(&read(project)?["native_id"])?),
                explicit_returns: true,
                source: json!({"tag":"unit"}),
                ..Default::default()
            },
        )?;
        Ok(Expression {
            cell: type_cell(&dtype, &self.named_types)?,
            facade: type_facade(
                &dtype,
                &self.type_facades,
                &self.named_types,
                None,
                &Value::Null,
            )?,
            raw: metric_id(&metric)?,
            dtype,
            project,
            source: None,
            declaration: None,
            dimension: true,
            method: None,
            namespace: None,
            projection: None,
        })
    }
    fn inspection_member(
        &mut self,
        request: &Value,
        receiver: &Expression,
        name: &str,
    ) -> Result<u64> {
        let reference = format!("@typeql:inspection:{}:{name}", receiver.facade);
        self.member(
            &json!({"kind":"member","ref":reference,"receiver":receiver.facade,
            "name":name,"scope":request["scope"],"location":request["location"]}),
        )?;
        integer(&self.values[&reference])
    }

    pub(in crate::module_graph) fn resolve_member(&self, request: &Value) -> Result<Value> {
        let receiver = self.expression(&request["receiver"])?;
        let (response, candidates) = self.lookup_record(request, &receiver, "resolve")?;
        let selected = response["value"]["candidates"]
            .as_array()
            .ok_or("missing member candidates")?;
        if selected.len() > 1 {
            return Err(format!("ambiguous metric {}", text(&request["name"])?).into());
        }
        let Some(selected) = selected.first() else {
            return Ok(Value::Null);
        };
        let mut candidate = candidates
            .iter()
            .find(|v| v["id"] == selected["id"])
            .ok_or("missing selected declaration")?
            .clone();
        candidate["path"] = selected["path"].clone();
        candidate["aliases"] = selected["aliases"].clone();
        Ok(json!({"candidate":candidate,"full":response["value"]["full"]}))
    }

    pub(in crate::module_graph) fn member_interface(&mut self, request: &Value) -> Result<Value> {
        let receiver = self.interface_receiver(request)?;
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let (catalogue, candidates) = self.lookup_record(request, &receiver, "interface")?;
        let catalogue = &catalogue["value"];
        let mut items = BTreeMap::<String, Value>::new();
        let source = crate::context::with(|c| c.catalog.borrow().sources.expand(raw.source_id))?;
        if source["tag"] == "group" {
            let mut names = source["key_names"]
                .as_object()
                .map(|keys| {
                    keys.keys()
                        .cloned()
                        .collect::<std::collections::BTreeSet<_>>()
                })
                .unwrap_or_default();
            for index in 1..=source["dimension_metrics"].as_array().map_or(0, Vec::len) {
                names.insert(format!("_{index}"));
            }
            for name in names {
                if !items.contains_key(&name) {
                    let metric = self.inspection_member(request, &receiver, &name)?;
                    items.insert(name.clone(),json!({"name":name,"metric":metric,"rank":1,"origin":"group-key","group_key":true}));
                }
            }
        }
        let mut accessible = self.semantics(receiver.project)?;
        accessible["method"] = json!("accessible");
        accessible["left"] = json!(receiver.dtype);
        for part in crate::set_requests::evaluate(&accessible)?["value"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let Some(path) = part["projection"].as_array().filter(|path| path.len() == 1) else {
                continue;
            };
            let name = text(&path[0])?;
            if items.contains_key(name) {
                continue;
            }
            if let Ok(metric) = self.inspection_member(request, &receiver, name) {
                items.insert(name.into(),json!({"name":name,"metric":metric,"origin":"projection","rank":1,"projection":path}));
            }
        }
        if raw.shape == crate::catalog::MetricShape::Struct {
            for name in raw.fields.keys() {
                if items
                    .get(name)
                    .is_some_and(|item| item["group_key"] == true)
                {
                    continue;
                }
                let metric = self.inspection_member(request, &receiver, name)?;
                items.insert(
                    name.clone(),
                    json!({"name":name,"metric":metric,"rank":1,
                    "description":crate::catalog::metric_data(raw.fields[name])?.doc}),
                );
            }
        } else {
            for name in catalogue["names"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if items.contains_key(name) {
                    continue;
                }
                let entry = &catalogue["entries"][name];
                let selected = entry["best"].as_array().ok_or("invalid interface winner")?;
                if selected.len() > 1 {
                    items.insert(
                        name.into(),
                        json!({"name":name,"rank":3,"error":format!("ambiguous metric {name}")}),
                    );
                    continue;
                }
                let Some(selected) = selected.first() else {
                    continue;
                };
                let mut member_record = request.clone();
                member_record["name"] = json!(name);
                member_record["ref"] = json!(format!(
                    "@typeql:inspection-value:{}:{name}",
                    receiver.facade
                ));
                let choice = match self.member_choice(&member_record, &receiver) {
                    Ok(choice) => choice,
                    Err(error @ CoreError::Invalid(_)) => {
                        items.insert(
                            name.into(),
                            json!({"name":name,"rank":3,"error":error.to_string()}),
                        );
                        continue;
                    }
                    Err(control) => return Err(control),
                };
                let (selected, declaration) = if let crate::lookup::Member::Declaration {
                    descriptor,
                    selected,
                } = &choice
                {
                    (selected.clone(), descriptor.clone())
                } else {
                    (
                        selected.clone(),
                        candidates
                            .iter()
                            .find(|v| v["id"] == selected["id"])
                            .ok_or("missing interface declaration")?
                            .clone(),
                    )
                };
                let facade = integer(&declaration["facade"])?;
                let syntax = &read(facade)?["syntax"];

                let reference = format!("@typeql:inspection-type:{}:{name}", receiver.facade);
                let record = json!({"ref":reference,"decl_reference":declaration["reference"]});
                let mut lowered = None;
                let (field, dtype) = match &choice {
                    crate::lookup::Member::Field {
                        metric, identity, ..
                    } => (
                        *metric,
                        if *identity {
                            receiver.dtype.clone()
                        } else {
                            crate::catalog::metric_data(*metric)?.returns.clone()
                        },
                    ),
                    crate::lookup::Member::GroupKey { .. } => {
                        self.apply_member_choice(&member_record, &receiver, choice.clone())?;
                        let facade = integer(&self.values[text(&member_record["ref"])?])?;
                        let value = self.expression(&json!(facade))?;
                        lowered = Some(facade);
                        (value.raw, value.dtype)
                    }
                    crate::lookup::Member::Declaration { .. } => (
                        match raw
                            .fields
                            .get(name)
                            .or_else(|| raw.semantic_fields.get(name))
                        {
                            Some(id) => *id,
                            None => integer(&syntax["value"])?,
                        },
                        text(&entry["result"])?.to_owned(),
                    ),
                    crate::lookup::Member::Projection(_) | crate::lookup::Member::Component => {
                        self.apply_member_choice(&member_record, &receiver, choice)?;
                        let metric = integer(&self.values[text(&member_record["ref"])?])?;
                        items.insert(
                            name.into(),
                            json!({"name":name,"metric":metric,"origin":"projection","rank":1}),
                        );
                        continue;
                    }
                    crate::lookup::Member::Namespace | crate::lookup::Member::Operation { .. } => {
                        continue
                    }
                };
                if lowered.is_none() {
                    self.expression_result(
                        &record,
                        &receiver,
                        field,
                        &dtype,
                        "inspection-member",
                        vec![receiver.cell.clone(), self.expression(&json!(facade))?.cell],
                        selected["path"].clone(),
                        Some(facade),
                    )?;
                }
                let mut metric = match lowered {
                    Some(metric) => metric,
                    None => integer(&self.values[&reference])?,
                };
                let mut lowering_error = Value::Null;
                if request["semantic"] != true && lowered.is_none() {
                    match self.apply_member_choice(&member_record, &receiver, choice) {
                        Ok(()) => metric = integer(&self.values[text(&member_record["ref"])?])?,
                        Err(error @ CoreError::Invalid(_)) => {
                            lowering_error = json!(error.to_string())
                        }
                        Err(control) => return Err(control),
                    }
                }
                let namespace = declaration["namespace"]
                    .as_str()
                    .filter(|name| !name.is_empty());
                let semantic = declaration["semantic_id"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .map(|id| {
                        let path = selected["path"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(".");
                        if path.is_empty() {
                            id.to_owned()
                        } else {
                            format!("{id}|projection={path}")
                        }
                    });
                let mut aliases = Vec::new();
                for alias in selected["aliases"].as_array().into_iter().flatten() {
                    if let Some(alias) = candidates.iter().find(|v| v["id"] == *alias) {
                        aliases.push(json!({"namespace":alias["namespace"],"name":alias["name"],"path":alias["export_path"]}));
                    }
                }
                items.insert(name.into(),json!({"name":name,"metric":metric,"description":syntax["doc"],
                    "definition":syntax["definition"],"declaration":facade,"declaration_reference":declaration["reference"],
                    "origin":declaration["origin"],"rank":if entry["full"]==true{1}else{2},
                    "domain":syntax["domain"],"projection":selected["path"],"namespace":namespace,
                    "namespace_rank":namespace.map(|_|declaration["namespace_rank"].clone()),
                    "export_path":declaration["export_path"].as_str().filter(|path|!path.is_empty()),
                    "export_name":declaration["name"],"semantic_id":semantic,"name_aliases":aliases,"lowering_error":lowering_error}));
            }
        }
        let mut items = items.into_values().collect::<Vec<_>>();
        if request["all_namespaces"] != true
            && request["scope"]["values"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|entry| entry.get("namespace_rank").is_some())
        {
            items.sort_by(|a, b| {
                a["namespace_rank"]
                    .as_u64()
                    .unwrap_or(0)
                    .cmp(&b["namespace_rank"].as_u64().unwrap_or(0))
                    .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
            });
            let mut unique = Vec::<Value>::new();
            let mut seen = BTreeMap::<String, usize>::new();
            for item in items {
                if let Some(id) = item["semantic_id"].as_str() {
                    if let Some(index) = seen.get(id).copied() {
                        unique[index]["name_aliases"].as_array_mut().unwrap().push(json!({"name":item["export_name"],"namespace":item["namespace"],"path":item["export_path"],"definition":item["definition"]}));
                        continue;
                    }
                    seen.insert(id.into(), unique.len());
                }
                unique.push(item);
            }
            items = unique;
        }
        items.sort_by(|a, b| {
            a["rank"]
                .as_u64()
                .cmp(&b["rank"].as_u64())
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
        });
        let mut result = self.operation_interface(&receiver)?;
        result["metrics"] = json!(items);
        Ok(result)
    }
}
