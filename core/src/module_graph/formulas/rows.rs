//! Row-valued calls use the same resolver and native row semantics as scalars.
use super::*;
use crate::catalog::MetricShape;

pub(super) type RowField = (String, u64, String, Value);
pub(super) struct RowOutput {
    pub raw: u64,
    pub fields: Vec<RowField>,
    pub formula: CellFormula,
    pub cell: CellId,
    pub owner: Value,
    pub info: Value,
}

impl Graph {
    pub(super) fn clone_formula(&self, raw: u64, dtype: &str, changes: &Value) -> Result<u64> {
        let original = crate::catalog::metric_data(raw)?;
        let mut draft = serde_json::to_value(original.as_ref())
            .map_err(|e| CoreError::Internal(e.to_string()))?;
        draft["source"] = original.source();
        draft["explicit_returns"] = json!(true);
        for (key, value) in changes.as_object().into_iter().flatten() {
            draft[key] = value.clone();
        }
        let null_type = self.semantics()?["null"].clone();
        let result = crate::metric_create::evaluate(
            &json!({"metric":draft,"scalar":{"method":"scalar_result","left":dtype,"null":null_type},
            "expression":changes.get("expression").unwrap_or(&json!(original.expression)),"formula":changes.get("formula").unwrap_or(&json!(original.formula))}),
        )?;
        metric_id(&result)
    }
    pub(super) fn selected_field(
        &mut self,
        record: &Value,
        receiver: &Expression,
        name: &str,
    ) -> Result<Expression> {
        let reference = format!("@typeql:field:{}:{name}", text(&record["ref"])?);
        self.member(&json!({"kind":"member","ref":reference,"receiver":receiver.facade,"name":name,"scope":record["scope"],"location":record["location"]}))?;
        self.expression(&json!(reference))
    }
    pub(super) fn row_fields(
        &mut self,
        record: &Value,
        receiver: &Expression,
        arguments: &[Value],
        inputs: &mut Vec<CellId>,
    ) -> Result<Vec<(String, u64, String, Value)>> {
        let name = receiver.method.as_deref().unwrap();
        let original = crate::catalog::metric_data(receiver.raw)?;
        let mut public_types = BTreeMap::new();
        for entry in read(receiver.facade)
            .ok()
            .as_ref()
            .and_then(|v| v["owner"]["catalog"].as_array())
            .into_iter()
            .flatten()
        {
            if let Some(id) = entry.as_u64() {
                if let Ok(spec) = read(id) {
                    if let (Some(name), Some(dtype)) = (
                        spec["syntax"]["name"].as_str(),
                        spec["syntax"]["dtype"].as_u64(),
                    ) {
                        public_types.insert(name.to_owned(), key(dtype)?);
                    }
                }
            }
        }
        let mut fields = Vec::new();
        if name == "select" {
            let entries = arguments
                .first()
                .map(|v| &v["entries"])
                .and_then(Value::as_object)
                .ok_or("select expects field names")?;
            for index in 1..=entries.len() {
                let name = text(
                    &entries
                        .get(&format!("n:{index}"))
                        .ok_or("select expects an array")?["value"],
                )?;
                if read(receiver.facade)?["kind"] == "Metric"
                    && !original.fields.contains_key(name)
                    && !original.semantic_fields.contains_key(name)
                {
                    return Err(format!("select references absent field {name}").into());
                }
                let value = self.selected_field(record, receiver, name)?;
                inputs.push(value.cell.clone());
                let raw = crate::catalog::metric_data(value.raw)?;
                fields.push((
                    name.into(),
                    value.raw,
                    value.dtype,
                    raw.doc.clone().map(Value::String).unwrap_or(Value::Null),
                ));
            }
            return Ok(fields);
        }
        for &id in &original.ordered_fields {
            let value = crate::catalog::metric_data(id)?;
            let name = value.name.clone().ok_or("row field has no name")?;
            let dtype = if value.returns == receiver.dtype {
                public_types
                    .get(&name)
                    .cloned()
                    .unwrap_or_else(|| value.returns.clone())
            } else {
                value.returns.clone()
            };
            fields.push((
                name,
                id,
                dtype,
                value.doc.clone().map(Value::String).unwrap_or(Value::Null),
            ));
        }
        if name == "drop" || name == "rename" {
            let first = arguments.first().ok_or("missing field selection")?;
            let entries = first["entries"]
                .as_object()
                .ok_or("field selection expects a table")?;
            if name == "drop" {
                let removed = entries
                    .values()
                    .filter_map(|v| v["value"].as_str())
                    .collect::<std::collections::BTreeSet<_>>();
                fields.retain(|(name, _, _, _)| !removed.contains(name.as_str()));
            } else {
                for (name, _, _, _) in &mut fields {
                    if let Some(value) = entries.get(&format!("s:{name}")) {
                        *name = text(&value["value"])?.into();
                    }
                }
                let mut names = std::collections::BTreeSet::new();
                for (name, _, _, _) in &fields {
                    if !names.insert(name) {
                        return Err(format!("rename creates duplicate field {name}").into());
                    }
                }
            }
            return Ok(fields);
        }
        for argument in arguments {
            let mut entries = Vec::new();
            if argument["kind"] == "fields" {
                for field in argument["entries"].as_array().ok_or("invalid field list")? {
                    entries.push((
                        text(&field["name"])?.to_owned(),
                        field["value"].clone(),
                        field["doc"].clone(),
                    ));
                }
            } else {
                for (key, value) in argument["entries"]
                    .as_object()
                    .ok_or("assign expects a field map")?
                {
                    entries.push((
                        key.strip_prefix("s:")
                            .ok_or("assign expects named fields")?
                            .into(),
                        value.clone(),
                        Value::Null,
                    ));
                }
            }
            for (name, mut value, mut doc) in entries {
                let (raw, dtype) = if let Some(reference) = value.get("reference") {
                    let expression = self.expression(reference)?;
                    (expression.raw, expression.dtype)
                } else if value["kind"] == "declaration" {
                    let dtype = text(&self.resolve(&value["dtype"])?)?.to_owned();
                    let parent = crate::catalog::metric_data(receiver.raw)?;
                    if !value["doc"].is_null() {
                        doc = value["doc"].clone();
                    }
                    let expression = json!({"tag":if value["unused"]==true{"unused"}else{"field"},"plan":parent.plan,"name":name});
                    let result = crate::metric_create::create(
                        &json!({"scalar":{"method":"scalar_result","left":dtype,"null":self.semantics()?["null"]},
                        "expression":expression,"formula":expression}),
                        crate::metric_create::Draft {
                            project_id: parent.project_id,
                            shape: MetricShape::Scalar,
                            source: parent.source(),
                            source_id: Some(parent.source_id),
                            name: Some(name.clone()),
                            doc: doc.as_str().map(str::to_owned),
                            explicit_returns: true,
                            unique: value["unique"] == true,
                            unused: value["unused"] == true,
                            unused_origins: (value["unused"] == true).then(|| {
                                vec![format!(
                                    "{}.{name}",
                                    parent.name.as_deref().unwrap_or("<model>")
                                )]
                            }),
                            ..Default::default()
                        },
                    )?;
                    (metric_id(&result)?, dtype)
                } else {
                    if let Some((_, old, _, _)) =
                        fields.iter().find(|(field, _, _, _)| field == &name)
                    {
                        value["dtype"] = json!(crate::catalog::metric_data(*old)?.dtype);
                    }
                    let (raw, dtype, _) = self.literal(&value, receiver)?;
                    (raw, dtype)
                };
                let previous = fields.iter().position(|(field, _, _, _)| field == &name);
                let entry = (name, raw, dtype, doc);
                if let Some(index) = previous {
                    fields[index] = entry;
                } else {
                    fields.push(entry);
                }
            }
        }
        Ok(fields)
    }
    pub(super) fn plan_rows(
        &self,
        receiver: &Expression,
        plan: u64,
        fields: &[(String, u64, String, Value)],
        filter: &[u64],
    ) -> Result<u64> {
        let previous = crate::catalog::metric_data(receiver.raw)?;
        let semantics = self.semantics()?;
        let mut schema = Vec::new();
        for (name, id, _, doc) in fields {
            let raw = crate::catalog::metric_data(*id)?;
            let storage = crate::set_requests::evaluate(
                &json!({"method":"storage","left":raw.dtype,"null":semantics["null"]}),
            )?;
            schema.push(json!({"name":name,"kind":storage["value"]["kind"],"nullable":raw.nullable,"unique":raw.unique,"unused":raw.unused,
                "type_key":raw.returns,"expression":raw.expression,"formula":raw.formula,"description":doc,"physical":raw.annotations.physical}));
        }
        let source_plan = previous
            .plan
            .ok_or("row transformation needs a source plan")?;
        let input_plan = crate::context::with(|c| c.catalog.borrow().plans.get(&source_plan))?
            .ok_or("missing row input plan")?;
        let identity = input_plan
            .identity
            .as_ref()
            .filter(|identity| fields.iter().any(|(name, _, _, _)| name == *identity));
        let input_source =
            crate::context::with(|c| c.catalog.borrow().sources.expand(previous.source_id))?;
        let source = json!({"tag":"plan","id":plan,"dependency_tag":if filter.is_empty(){"project"}else{"filter"},"input":input_source,"conditions":filter});
        let conditions = filter
            .iter()
            .map(|id| Ok(crate::catalog::metric_data(*id)?.expression))
            .collect::<Result<Vec<_>>>()?;
        crate::catalog::evaluate(
            &json!({"method":"register","plans":[{"id":plan,"tag":if filter.is_empty(){"project"}else{"filter"},
            "name":previous.name.as_deref().unwrap_or("View"),"input":source_plan,"identity":identity,"schema":schema,"conditions":conditions}]}),
        )?;
        let mut values = BTreeMap::new();
        let mut ordered = Vec::new();
        for (name, id, _, doc) in fields {
            let original = crate::catalog::metric_data(*id)?;
            let draft = crate::metric_create::Draft {
                project_id: original.project_id,
                shape: MetricShape::Scalar,
                source: source.clone(),
                name: Some(name.clone()),
                doc: doc
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| original.doc.clone()),
                unique: original.unique,
                explicit_returns: true,
                nullable: Some(original.nullable),
                unused: original.unused,
                unused_origins: original.unused_origins.clone(),
                parents: vec![*id],
                annotations: original.annotations.clone(),
                true_refinements: original.true_refinements.clone(),
                false_refinements: original.false_refinements.clone(),
                ..Default::default()
            };
            let result = crate::metric_create::create(
                &json!({"scalar":{"method":"scalar_result","left":original.returns,"null":semantics["null"]},
                "expression":{"tag":"field","plan":plan,"name":name},"formula":original.formula}),
                draft,
            )?;
            let raw = metric_id(&result)?;
            values.insert(name.clone(), raw);
            ordered.push(raw);
        }
        let result = crate::metric_create::create(
            &json!({"scalar":{"method":"scalar_result","left":previous.returns,"null":semantics["null"]},
            "expression":{"tag":"record","plan":plan},"formula":{"tag":"record","plan":plan}}),
            crate::metric_create::Draft {
                project_id: previous.project_id,
                shape: MetricShape::Row,
                source,
                plan: Some(plan),
                name: previous.name.clone(),
                doc: previous.doc.clone(),
                fields: values,
                ordered_fields: ordered,
                explicit_returns: true,
                parents: vec![receiver.raw],
                ..Default::default()
            },
        )?;
        metric_id(&result)
    }
    pub(super) fn row_call(
        &mut self,
        record: &Value,
        receiver: &Expression,
        arguments: &[Value],
        mut inputs: Vec<CellId>,
        syntax: Value,
    ) -> Result<()> {
        let name = receiver.method.as_deref().unwrap();
        let parent = crate::catalog::metric_data(receiver.raw)?;
        if parent.shape != MetricShape::Row {
            return Err(format!("{name} expects a row metric").into());
        }
        let owner = read(receiver.facade)?["owner"].clone();
        let mut fields = self.row_fields(
            record,
            receiver,
            if name == "filter" { &[] } else { arguments },
            &mut inputs,
        )?;
        let mut conditions = Vec::new();
        let mut condition_types = Vec::new();
        if name == "filter" {
            for argument in arguments {
                let mut raw = if let Some(reference) = argument.get("reference") {
                    self.expression(reference)?.raw
                } else {
                    let boolean = if argument["kind"] == "nil" {
                        json!({"kind":"boolean","value":false})
                    } else {
                        argument.clone()
                    };
                    self.literal(&boolean, receiver)?.0
                };
                let value = crate::catalog::metric_data(raw)?;
                let kind = storage(&value.dtype)?;
                if kind["kind"] != "boolean" {
                    let dtype = argument
                        .get("reference")
                        .map(|v| self.expression(v).map(|e| e.dtype))
                        .transpose()?
                        .unwrap_or(value.returns.clone());
                    let semantics = self.semantics()?;
                    let unit = text(&semantics["builtins"]["Unit"])?;
                    let optional = crate::context::with_sets(|e| {
                        e.combine("union", unit, text(&semantics["null"])?)
                    })?;
                    if !crate::context::with_sets(|e| e.subtype(&dtype, &optional))? {
                        return Err("filter condition requires boolean".into());
                    }
                    raw = if crate::context::with_sets(|e| {
                        e.disjoint(&dtype, text(&semantics["null"])?)
                    })? {
                        self.literal(&json!({"kind":"boolean","value":true}), receiver)?
                            .0
                    } else {
                        metric_id(&crate::metric_operation::apply(
                            crate::metric_operation::Operation::NullCheck,
                            raw,
                            &[],
                            &json!({"negated":true}),
                            &semantics,
                            None,
                        )?)?
                    };
                }
                condition_types.push(json!({"member_of":argument.get("member_of").map(|v|self.resolve(v)).transpose()?,
                    "same_receiver":argument.get("member").map(|v|self.resolve(v)).transpose()?.and_then(|v|v.as_u64())==Some(receiver.facade)}));
                conditions.push(raw);
            }
            let refinements = conditions
                .iter()
                .map(|id| crate::catalog::metric_data(*id))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flat_map(|m| m.true_refinements.clone())
                .map(
                    |r| json!({"target":r.target,"type":r.subtype,"preserve_null":r.preserve_null}),
                )
                .collect::<Vec<_>>();
            if !refinements.is_empty() {
                let mut semantics = self.semantics()?;
                semantics["method"] = json!("refine_metrics");
                let result = crate::rows::refine(
                    &json!({"metric":receiver.raw,"semantics":semantics,"refinements":refinements}),
                )?;
                let mut refined = receiver.clone();
                refined.raw = integer(&result["root"])?;
                fields = self.row_fields(record, &refined, &[], &mut inputs)?;
            }
        }
        if name != "select" {
            let owner_cell = read(receiver.facade)?["cell"].as_str().map(str::to_owned);
            if let Some(owner_cell) = owner_cell {
                if let Some(composition) =
                    crate::context::with(|c| c.store.cell_name(&owner_cell, "*"))?
                {
                    inputs.push(composition.cell);
                }
            }
        }
        let formula = CellFormula {
            operation: "call".into(),
            inputs,
            literals: json!({"method":name,"arguments":syntax}),
        };
        let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
        let plan = handle("cell-row-plan", &cell)?;
        let raw = if name == "alias" {
            let mut semantic = parent.semantic_fields.clone();
            for (name, id, _, _) in &fields {
                if !parent.fields.contains_key(name) {
                    semantic.insert(name.clone(), *id);
                }
            }
            self.clone_formula(
                receiver.raw,
                &receiver.dtype,
                &json!({"semantic_fields":semantic}),
            )?
        } else {
            self.plan_rows(receiver, plan, &fields, &conditions)?
        };
        let public = fields
            .iter()
            .map(|(name, _, dtype, _)| (name.clone(), dtype.clone()))
            .collect::<BTreeMap<_, _>>();
        let entries = arguments.first().and_then(|v| v["entries"].as_object());
        let rename = if name == "rename" {
            entries
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| {
                    Some((
                        k.strip_prefix("s:")?.to_owned(),
                        v["value"].as_str()?.to_owned(),
                    ))
                })
                .collect::<BTreeMap<_, _>>()
        } else {
            BTreeMap::new()
        };
        let drop = if name == "drop" {
            entries
                .into_iter()
                .flatten()
                .filter_map(|(_, v)| v["value"].as_str())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let mut info = crate::rows::view(
            &json!({"receiver":receiver.raw,"result":raw,"name":name,"receiver_type":receiver.dtype,
            "row_fields":owner["row_fields"]==true,"public_fields":public,"assigned":public,"rename":rename,"drop":drop,"masked":owner["masked_fields"].as_object().cloned().unwrap_or_default(),"imported":owner["imported_fields"],"conditions":condition_types}),
        )?;
        info["reuse"] = record["reuse"].clone();
        self.row_output(
            record,
            receiver,
            RowOutput {
                raw,
                fields,
                formula,
                cell,
                owner,
                info,
            },
        )
    }
    pub(super) fn row_output(
        &mut self,
        record: &Value,
        receiver: &Expression,
        output: RowOutput,
    ) -> Result<()> {
        let RowOutput {
            raw,
            fields,
            formula,
            cell,
            owner,
            info,
        } = output;
        debug_assert_eq!(cell, formula.id()?);
        let mut dtype = text(&info["type"])?.to_owned();
        let field_types = fields
            .iter()
            .map(|(name, _, dtype, _)| {
                Ok(json!({"name":name,"type":inferred_type_hash(dtype,&self.named_types)?}))
            })
            .collect::<Result<Vec<_>>>()?;
        let type_hash = hash(
            &json!({"base":inferred_type_hash(&dtype,&self.named_types)?,"fields":field_types,"refinement":info["filtered"]==true}),
        )?;
        let cell = complete(formula, type_hash, json!({"fields":field_types}))?;
        let facade = handle("cell-row-view-facade", &cell)?;
        let mut filtered = false;
        if info["filtered"] == true {
            filtered = true;
            let target = format!("r{}", handle("cell-refinement-type", &cell)?);
            let source = crate::context::with_sets(|e| e.node(&dtype))?;
            let mut node = crate::sets::Node::syntax(target.clone(), "refinement");
            // The receiver can be a public alias of an anonymous row type.
            // Keep that name when introducing its filtered subset.
            node.name = read(receiver.facade)?["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .unwrap_or(&source.name)
                .to_owned();
            node.parent = dtype.clone();
            node.base_union = true;
            crate::context::with_sets(|e| e.insert(node))?;
            dtype = target;
            self.named_types.insert(dtype.clone(), cell.clone());
        }
        let mut dtype_facade = type_facade(
            &dtype,
            &self.type_facades,
            &self.named_types,
            None,
            &Value::Null,
        )?;
        if info["name"].is_string() || info["shape"].is_object() {
            let mut body = read(dtype_facade)?;
            if info["name"].is_string() {
                body["name"] = info["name"].clone();
                body["named"] = json!(true);
                body["alias"] = json!(true);
            }
            if info["shape"].is_object() {
                body["shape"] = info["shape"].clone();
            }
            body["literal_variants"] = info["literal_variants"].clone();
            body["definition"] = record["location"].clone();
            dtype_facade = handle("cell-row-public-type", &(&cell, &body["name"]))?;
            definition(dtype_facade, body, false)?;
        }
        let metric_facade = handle("cell-row-value", &cell)?;
        definition(
            metric_facade,
            json!({"kind":"Metric","native_id":raw,"project":receiver.project}),
            false,
        )?;
        let inherited = info["inherit_catalog"] == true
            || info["action"] == "view" && owner["row_fields"] != true;
        let mut catalog = if inherited {
            owner["catalog"]
                .as_array()
                .into_iter()
                .flatten()
                .map(integer)
                .collect::<Result<Vec<_>>>()?
        } else {
            vec![facade]
        };
        if inherited && !filtered && owner["physical"] != true && dtype != receiver.dtype {
            // A narrowed view retains its lexical declarations. Resolve the
            // complete interface once, with the same precedence as member access.
            let mut scope = record.clone();
            scope["name"] = Value::Null;
            let candidates = self.lexical_candidates(&scope, receiver)?;
            let mut request = self.semantics()?;
            request["method"] = json!("catalog");
            request["left"] = json!(dtype);
            request["declarations"] = json!(candidates);
            request["selected_namespaces"] = json!(record["scope"]["values"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|v| v.get("namespace_rank").is_some()));
            let resolved = crate::lookup::evaluate(&request)?;
            let facades = candidates
                .iter()
                .map(|candidate| Ok((integer(&candidate["id"])?, integer(&candidate["facade"])?)))
                .collect::<Result<BTreeMap<_, _>>>()?;
            let mut known = catalog
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>();
            for entry in resolved["value"]["entries"]
                .as_object()
                .into_iter()
                .flat_map(|entries| entries.values())
            {
                for winner in entry["best"].as_array().into_iter().flatten() {
                    if let Some(&facade) = facades.get(&integer(&winner["id"])?) {
                        if known.insert(facade) {
                            catalog.push(facade);
                        }
                    }
                }
            }
        }
        let mut members = Vec::new();
        let row = crate::catalog::metric_data(raw)?;
        if filtered {
            let plan = row
                .plan
                .map(|id| crate::context::with(|c| c.catalog.borrow().plans.get(&id)))
                .transpose()?
                .flatten();
            let identity = plan
                .as_ref()
                .and_then(|p| p.identity.as_deref())
                .unwrap_or("__fact");
            crate::catalog::evaluate(
                &json!({"method":"source","project":read(receiver.project)?["native_id"],"type":dtype,"source":{"plan":row.plan,"identity":identity,"source_id":row.source_id}}),
            )?;
        }
        for (name, _, field_type, doc) in fields.iter().filter(|_| !inherited) {
            let identity = info["identity"].as_str() == Some(name.as_str());
            if let Some(reused) = info["reuse"][name].as_u64() {
                catalog.push(reused);
                members.push(self.expression(&json!(reused))?.cell);
                continue;
            }
            let result = type_cell(field_type, &self.named_types)?;
            let type_hash = crate::context::with(|c| c.store.cell_result(&result))?
                .ok_or(CoreError::Preparing)?
                .type_hash;
            let member = complete(
                CellFormula {
                    operation: "row-field".into(),
                    inputs: vec![cell.clone(), result.clone()],
                    literals: json!(name),
                },
                type_hash,
                json!({"type":result}),
            )?;
            let member_facade = handle("cell-row-field-facade", &member)?;
            let declaration = handle("cell-row-field-declaration", &member)?;
            let native = *row
                .fields
                .get(name)
                .or_else(|| row.semantic_fields.get(name))
                .ok_or("missing projected field")?;
            let computed = row.semantic_fields.contains_key(name);
            let preferred = info["public_types"][name]
                .as_u64()
                .filter(|id| key(*id).is_ok_and(|key| key == *field_type));
            let dtype_facade = match preferred {
                Some(id) => id,
                None => type_facade(
                    field_type,
                    &self.type_facades,
                    &self.named_types,
                    None,
                    &Value::Null,
                )?,
            };
            definition(
                member_facade,
                json!({"kind":"Expression","cell":member.0,"syntax":{"value":native,"dtype":dtype_facade,"project":receiver.project,
                "source":facade,"domain":facade,"native_id":declaration,"name":name,"internal":name,"doc":doc,"definition":record["location"],
                "declaration":true,"identity":identity,"inverse":identity,"formula":computed,"imported":true,"result_local":info["result_local"]!=false,"components":[]}}),
                false,
            )?;
            crate::catalog::evaluate(
                &json!({"method":"register","declarations":[{"id":declaration,"cell":member.0,"project":read(receiver.project)?["native_id"],"name":name,"domain":dtype,"result":field_type,
                "definition":record["location"],"identity":identity,"application":{"value":native,"domain":raw,"internal":name,"formula":computed,"identity":identity,
                "source_type":row.source(),"graph":{"version":1,"arena":true,"plans":[],"source":{"tag":"unit"}}}}]}),
            )?;
            self.cells.insert(member_facade, member.clone());
            if info["result_local"] == false {
                crate::context::with(|c| {
                    c.store.cell_bind(crate::storage::PROJECT_DECLARATIONS,&declaration.to_string(),
                    &CellName{cell:member.clone(),metadata:json!({"facade":member_facade,"declaration":declaration,"project_rank":0})})
                })?;
            }
            catalog.push(member_facade);
            members.push(member);
        }
        let member_types = members
            .iter()
            .zip(&fields)
            .map(|(cell, (name, _, _, _))| {
                let result = crate::context::with(|c| c.store.cell_result(cell))?
                    .ok_or(CoreError::Preparing)?;
                Ok(json!({"name":name,"type":result.type_hash,"value":result.value}))
            })
            .collect::<Result<Vec<_>>>()?;
        let composition = if inherited {
            let receiver = read(receiver.facade)?;
            crate::context::with(|c| {
                c.store
                    .cell_name(receiver["cell"].as_str().unwrap_or(""), "*")
            })?
            .map(|binding| binding.cell)
        } else {
            None
        };
        let composition = match composition {
            Some(cell) => cell,
            None => complete(
                CellFormula {
                    operation: "composition".into(),
                    inputs: members,
                    literals: json!(fields.iter().map(|f| &f.0).collect::<Vec<_>>()),
                },
                hash(&member_types)?,
                json!({"members":member_types}),
            )?,
        };
        crate::context::with(|c| {
            c.store.cell_bind(
                &cell.0,
                "*",
                &CellName {
                    cell: composition,
                    metadata: json!({}),
                },
            )
        })?;
        let public_name = info
            .get("name")
            .cloned()
            .unwrap_or(read(dtype_facade)?["name"].clone());
        let location = if info["action"] == "view" && !filtered {
            read(dtype_facade)?["definition"].clone()
        } else {
            record["location"].clone()
        };
        definition(
            facade,
            json!({"kind":"Dimension","cell":cell.0,"key":dtype,"name":public_name,"named":true,"alias":true,"filtered":filtered,"definition":location,
            "description":record["description"],"owner":{"project":receiver.project,"dtype":dtype_facade,"value":metric_facade,"catalog":catalog,"group_result":info["group_result"]==true,
                "lifted_fields":if inherited{owner["lifted_fields"].as_object().cloned().unwrap_or_default()}else{info["reuse"].as_object().cloned().unwrap_or_default()},
                "row_fields":if inherited{owner["row_fields"]==true}else{info["row_fields"]!=false},"view":inherited,"physical":info["physical"]==true || info["action"]=="view" && owner["physical"]==true,
                "masked_fields":info["masked"],"imported_fields":info["imported"],
                "declared_fields":row.fields.keys().chain(row.semantic_fields.keys()).map(|name|(name,true)).collect::<BTreeMap<_,_>>()},"metadata":null,"shape":info["shape"],"canonical":null,"literal_variants":info["literal_variants"]}),
            false,
        )?;
        self.cells.insert(facade, cell.clone());
        self.expressions.insert(
            facade,
            Expression {
                cell,
                facade,
                raw,
                dtype,
                project: receiver.project,
                source: Some(facade),
                declaration: None,
                dimension: true,
                method: None,
                namespace: None,
                projection: None,
            },
        );
        self.values.insert(
            format!("{}:type", text(&record["ref"])?),
            read(facade)?["key"].clone(),
        );
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        self.values.insert(
            format!("{}:value", text(&record["ref"])?),
            json!(metric_facade),
        );
        self.projections
            .insert(facade, text(&record["ref"])?.into());
        Ok(())
    }
}
