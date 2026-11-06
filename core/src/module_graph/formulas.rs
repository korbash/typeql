//! Expression syntax is resolved here, after names have become cell inputs.
//! Lua supplies lexical references and never chooses a field or an overload.
use super::*;
mod finite;
mod models;
mod presentation;
mod products;
mod reverse;
mod rows;
mod sdk;
mod support;

#[derive(Clone)]
pub(super) struct Expression {
    pub(super) cell: CellId,
    pub(super) facade: u64,
    pub(super) raw: u64,
    pub(super) dtype: String,
    pub(super) project: u64,
    pub(super) source: Option<u64>,
    pub(super) declaration: Option<u64>,
    pub(super) dimension: bool,
    pub(super) method: Option<String>,
    pub(super) namespace: Option<String>,
    pub(super) projection: Option<BTreeMap<String, u64>>,
}
pub(super) fn read(id: u64) -> Result<Value> {
    crate::context::with(|c| c.store.read_definition(id))
}
fn key(id: u64) -> Result<String> {
    Ok(text(&read(id)?["key"])?.into())
}
fn metric_id(value: &Value) -> Result<u64> {
    integer(
        value
            .get("id")
            .or_else(|| value.get("existing"))
            .unwrap_or(&Value::Null),
    )
}
impl Graph {
    pub(super) fn expression(&self, reference: &Value) -> Result<Expression> {
        let id = integer(&self.resolve(reference)?)?;
        if let Some(value) = self.expressions.get(&id) {
            return Ok(value.clone());
        }
        let spec = read(id)?;
        if spec["kind"] == "Error" {
            return Err(text(&spec["message"])?.into());
        }
        if let Some(method) = spec["syntax"]["method_name"].as_str() {
            let mut receiver = self.expression(&spec["syntax"]["method_receiver"])?;
            receiver.method = Some(method.into());
            receiver.cell = CellId(text(&spec["cell"])?.into());
            return Ok(receiver);
        }
        if let Some(namespace) = spec["syntax"]["member_namespace"].as_str() {
            let mut receiver = self.expression(&spec["syntax"]["namespace_receiver"])?;
            receiver.namespace = Some(namespace.into());
            receiver.cell = CellId(text(&spec["cell"])?.into());
            return Ok(receiver);
        }
        let (raw, dtype, project, source, declaration, dimension) = match spec["kind"].as_str() {
            Some("Metric") => {
                let raw = integer(&spec["native_id"])?;
                let metric = crate::catalog::metric_data(raw)?;
                (
                    raw,
                    metric.returns.clone(),
                    spec["project"].as_u64().unwrap_or(0),
                    None,
                    None,
                    false,
                )
            }
            Some("Dimension") => {
                let owner = &spec["owner"];
                (
                    integer(&read(integer(&owner["value"])?)?["native_id"])?,
                    text(&spec["key"])?.into(),
                    integer(&owner["project"])?,
                    Some(id),
                    None,
                    true,
                )
            }
            Some("Expression") => {
                let syntax = &spec["syntax"];
                (
                    integer(&syntax["value"])?,
                    key(integer(&syntax["dtype"])?)?,
                    syntax["project"]
                        .as_u64()
                        .or_else(|| self.projects.get("").map(|p| p.facade))
                        .unwrap_or(0),
                    syntax["source"].as_u64(),
                    Some(id).filter(|_| syntax["declaration"] == true),
                    false,
                )
            }
            _ => return Err("expected a dimension or expression reference".into()),
        };
        let cell = self
            .cells
            .get(&id)
            .cloned()
            .or_else(|| spec["cell"].as_str().map(|s| CellId(s.into())))
            .map(Ok)
            .unwrap_or_else(|| self.formula_input(raw, &dtype))?;
        let projection = spec["syntax"]["projection"]
            .as_object()
            .map(|fields| {
                fields
                    .iter()
                    .map(|(name, facade)| {
                        let field = read(integer(facade)?)?;
                        let raw = field["native_id"]
                            .as_u64()
                            .or_else(|| field["syntax"]["value"].as_u64())
                            .ok_or("invalid projection metric")?;
                        Ok((name.clone(), raw))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()
            })
            .transpose()?;
        Ok(Expression {
            cell,
            facade: id,
            raw,
            dtype,
            project,
            source,
            declaration,
            dimension,
            method: None,
            namespace: None,
            projection,
        })
    }
    pub(super) fn semantics(&self, project: u64) -> Result<Value> {
        let _ = project;
        let builtins = crate::context::with(|c| c.store.cell_members("@sdk"))?;
        let builtins = builtins
            .into_iter()
            .map(|(name, binding)| (name, binding.metadata["key"].clone()))
            .collect::<serde_json::Map<_, _>>();
        Ok(json!({"method":"scalar_result","null":builtins["Null"],"builtins":builtins,"known":[]}))
    }
    fn expression_result(
        &mut self,
        record: &Value,
        input: &Expression,
        raw: u64,
        dtype: &str,
        operation: &str,
        inputs: Vec<CellId>,
        literals: Value,
        declaration: Option<u64>,
    ) -> Result<()> {
        let type_cell = type_cell(dtype, &self.named_types)?;
        let type_hash = crate::context::with(|c| c.store.cell_result(&type_cell))?
            .ok_or(CoreError::Preparing)?
            .type_hash;
        let cell = complete(
            CellFormula {
                operation: operation.into(),
                inputs,
                literals,
            },
            type_hash,
            json!({"type":type_cell}),
        )?;
        let facade = handle("cell-expression-facade", &(&cell, declaration))?;
        let projection = if operation == "member" {
            input.projection.clone()
        } else {
            None
        };
        let mut projected = BTreeMap::new();
        for (name, native) in projection.as_ref().into_iter().flatten() {
            let metric = handle("cell-projection-metric", &(&cell, name))?;
            definition(
                metric,
                json!({"kind":"Metric","native_id":native,"project":input.project}),
                false,
            )?;
            projected.insert(name.clone(), metric);
        }
        let preferred = read(declaration.unwrap_or(input.facade))
            .ok()
            .and_then(|v| {
                v["syntax"]["dtype"]
                    .as_u64()
                    .or_else(|| v["owner"]["dtype"].as_u64())
            })
            .filter(|id| key(*id).is_ok_and(|key| key == dtype));
        let dtype_facade = match preferred {
            Some(id) => id,
            None => type_facade(
                dtype,
                &self.type_facades,
                &self.named_types,
                None,
                &Value::Null,
            )?,
        };
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{
            "value":raw,"dtype":dtype_facade,"project":if input.project==0{None}else{Some(input.project)},"source":input.source,
            "decl":declaration,"projection":if projection.is_some(){json!(projected)}else{Value::Null},"declaration":false,"components":[]}}),
            false,
        )?;
        let value = Expression {
            cell: cell.clone(),
            facade,
            raw,
            dtype: dtype.into(),
            project: input.project,
            source: input.source,
            declaration,
            dimension: false,
            method: None,
            namespace: None,
            projection,
        };
        self.expressions.insert(facade, value);
        self.cells.insert(facade, cell);
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        self.projections
            .insert(facade, text(&record["ref"])?.into());
        Ok(())
    }
    pub(super) fn rejected_syntax(
        &self,
        record: &Value,
        inputs: &mut Vec<CellId>,
    ) -> Result<Value> {
        let syntax = match record["kind"].as_str() {
            Some("member") => {
                json!({"receiver":{"reference":record["receiver"]},"name":record["name"]})
            }
            Some("call") => {
                json!({"callee":{"reference":record["callee"]},"arguments":record["arguments"]})
            }
            Some("binary") => {
                json!({"left":record["left"],"right":record["right"],"operator":record["operator"]})
            }
            Some("unary") => {
                json!({"value":{"reference":record["value"]},"operator":record["operator"]})
            }
            Some("formula") => record["formula"].clone(),
            Some("sdk") => record["fields"].clone(),
            _ => Value::Null,
        };
        self.argument_formula(&syntax, inputs)
    }
    fn argument_formula(&self, argument: &Value, inputs: &mut Vec<CellId>) -> Result<Value> {
        if let Some(dtype) = argument.get("dtype") {
            let key = self.resolve(dtype)?;
            inputs.push(type_cell(text(&key)?, &self.named_types)?);
            let mut value = argument
                .as_object()
                .cloned()
                .ok_or("invalid typed argument")?;
            value.insert("dtype".into(), json!({"input":inputs.len()-1}));
            value.remove("sets");
            value.remove("doc");
            return Ok(Value::Object(value));
        }
        if let Some(dimension) = argument.get("dimension") {
            let key = self.resolve(dimension)?;
            inputs.push(type_cell(text(&key)?, &self.named_types)?);
            return Ok(json!({"dimension":inputs.len()-1}));
        }
        if let Some(reference) = argument.get("reference") {
            inputs.push(self.expression(reference)?.cell);
            return Ok(json!({"input":inputs.len()-1}));
        }
        Ok(match argument {
            Value::Array(values) => Value::Array(
                values
                    .iter()
                    .map(|v| self.argument_formula(v, inputs))
                    .collect::<Result<Vec<_>>>()?,
            ),
            Value::Object(values) => Value::Object(
                values
                    .iter()
                    .filter(|(k, _)| k.as_str() != "sets" && k.as_str() != "doc")
                    .map(|(k, v)| Ok((k.clone(), self.argument_formula(v, inputs)?)))
                    .collect::<Result<serde_json::Map<_, _>>>()?,
            ),
            _ => argument.clone(),
        })
    }
    pub(super) fn formula(&mut self, record: &Value) -> Result<()> {
        self.flush()?;
        match text(&record["kind"])? {
            "sdk" => self.sdk(record),
            "binary" => {
                let operands = [&record["left"], &record["right"]];
                let anchor = operands
                    .iter()
                    .find_map(|arg| arg.get("reference"))
                    .ok_or("binary operation requires a metric")?;
                let anchor = self.expression(anchor)?;
                let mut inputs = Vec::new();
                let mut arguments = Vec::new();
                let mut literals = Vec::new();
                let mut types = Vec::new();
                for argument in operands {
                    if let Some(reference) = argument.get("reference") {
                        let value = self.expression(reference)?;
                        inputs.push(value.cell);
                        arguments.push(json!({"handle":value.raw}));
                        types.push(json!(value.dtype));
                        literals.push(Value::Null);
                    } else {
                        arguments
                            .push(json!({"kind":argument["kind"],"literal":argument["value"]}));
                        literals.push(argument.clone());
                        let carrier = match argument["kind"].as_str() {
                            Some("number") => "Number",
                            Some("string") => "String",
                            Some("boolean") => "Bool",
                            _ => "Null",
                        };
                        let builtin = self.semantics(anchor.project)?["builtins"][carrier].clone();
                        types.push(if let Some(dtype)=argument.get("dtype"){self.resolve(dtype)?}else if carrier=="Null"{builtin}else{
                            crate::set_requests::evaluate(&json!({"method":"literal","left":builtin,"value":argument["value"]}))?["value"]["type"].clone()
                        });
                    }
                }
                let mut semantics = self.semantics(anchor.project)?;
                semantics["left"] = types[0].clone();
                semantics["right"] = types[1].clone();
                semantics["integer"] = semantics["builtins"]["Integer"].clone();
                semantics["operator"] = record["operator"].clone();
                let result = crate::lowering::binary(
                    &json!({"semantics":semantics,"operator":record["operator"],"left":arguments[0],"right":arguments[1]}),
                )?;
                let raw = integer(&result["id"])?;
                let dtype = crate::catalog::metric_data(raw)?.returns.clone();
                self.expression_result(
                    record,
                    &anchor,
                    raw,
                    &dtype,
                    "binary",
                    inputs,
                    json!({"operator":record["operator"],"literals":literals}),
                    None,
                )
            }
            "unary" => {
                let input = self.expression(&record["value"])?;
                let mut semantics = self.semantics(input.project)?;
                semantics["left"] = json!(input.dtype);
                let result = crate::metric_operation::evaluate(
                    &json!({"name":"unary","receiver":input.raw,"arguments":[],"options":{"operator":record["operator"]},"semantics":semantics}),
                )?;
                let raw = integer(&result["id"])?;
                let temporal = crate::set_requests::evaluate(
                    &json!({"method":"temporal_info","left":input.dtype,"null":semantics["null"],"builtins":semantics["builtins"]}),
                )?;
                let dtype = if temporal["value"].is_object() {
                    input.dtype.clone()
                } else {
                    crate::catalog::metric_data(raw)?.returns.clone()
                };
                self.expression_result(
                    record,
                    &input,
                    raw,
                    &dtype,
                    "unary",
                    vec![input.cell.clone()],
                    record["operator"].clone(),
                    None,
                )
            }
            "member" => self.member(record),
            "call" => self.call(record),
            "formula" => self.formula_declaration(record),
            _ => unreachable!(),
        }?;
        if record["raw_result"] == true {
            let value = self.expression(&record["ref"])?;
            if value.method.is_some() || value.namespace.is_some() {
                return Ok(());
            }
            let facade = handle("cell-metric-facade", &value.cell)?;
            definition(
                facade,
                json!({"kind":"Metric","cell":value.cell.0,"native_id":value.raw,
                "project":if value.project==0{None}else{Some(value.project)}}),
                false,
            )?;
            self.cells.insert(facade, value.cell.clone());
            self.expressions.insert(
                facade,
                Expression {
                    facade,
                    dimension: false,
                    ..value
                },
            );
            self.values
                .insert(text(&record["ref"])?.into(), json!(facade));
        }
        Ok(())
    }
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
        for facade in indexed
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
        {
            let value = read(facade)?;
            let syntax = &value["syntax"];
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
                        && d["last"].as_u64().unwrap_or(0) >= scope["last"].as_u64().unwrap_or(0))
            {
                candidates
                    .entry(facade)
                    .or_insert_with(|| json!({"facade":facade,"origin":"outer","syntax":syntax}));
            }
        }
        let mut inventory = candidates.into_values().collect::<Vec<_>>();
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
                "scope_identity":value["facade"],"declaration_path":definition["path"],"scope_depth":depth,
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
    fn member(&mut self, record: &Value) -> Result<()> {
        let receiver = self.expression(&record["receiver"])?;
        if let Some(namespace) = &receiver.namespace {
            let mut record = record.clone();
            record["receiver"] = json!(receiver.facade);
            if matches!(namespace.as_str(), "fields" | "ops") {
                record["access"] = json!(namespace);
            } else {
                record["name"] = json!(format!("{namespace}.{}", text(&record["name"])?));
            }
            return self.member(&record);
        }
        let name = text(&record["name"])?;
        if name == "inverse" && receiver.declaration.is_some() {
            return self.method(record, receiver, name, false);
        }
        if record["access"].is_null() && matches!(name, "fields" | "ops") {
            let receiver_type = crate::context::with(|c| c.store.cell_result(&receiver.cell))?
                .ok_or(CoreError::Preparing)?
                .type_hash;
            let cell = complete(
                CellFormula {
                    operation: "member-namespace".into(),
                    inputs: vec![receiver.cell.clone()],
                    literals: json!(name),
                },
                hash(&json!({"namespace":name,"receiver":receiver_type}))?,
                json!({"namespace":name,"receiver":receiver.cell}),
            )?;
            let facade = handle("member-namespace", &cell)?;
            let dtype = type_facade(
                &receiver.dtype,
                &self.type_facades,
                &self.named_types,
                None,
                &Value::Null,
            )?;
            definition(
                facade,
                json!({"kind":"Expression","cell":cell.0,"syntax":{
                "value":receiver.raw,"dtype":dtype,"project":receiver.project,"source":receiver.source,"components":[],
                "member_namespace":name,"namespace_receiver":receiver.facade}}),
                false,
            )?;
            let mut value = receiver;
            value.namespace = Some(name.into());
            value.cell = cell;
            self.expressions.insert(facade, value);
            self.values
                .insert(text(&record["ref"])?.into(), json!(facade));
            return Ok(());
        }
        if record["access"] == "ops" {
            return self.method(record, receiver, name, false);
        }
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let source = crate::context::with(|c| c.catalog.borrow().sources.expand(raw.source_id))?;
        if source["tag"] == "group" {
            let index = source["key_names"][name]
                .as_u64()
                .or_else(|| name.strip_prefix('_').and_then(|v| v.parse::<u64>().ok()));
            if let Some(index) = index {
                let id = source["dimension_metrics"]
                    .as_array()
                    .and_then(|v| index.checked_sub(1).and_then(|i| v.get(i as usize)))
                    .ok_or("group key index out of range")?;
                let key_metric = crate::catalog::metric_data(integer(id)?)?;
                let mut semantics = self.semantics(receiver.project)?;
                semantics["method"] = json!("group_key_type");
                semantics["left"] = json!(key_metric.returns);
                semantics["expression"] = json!(key_metric.expression);
                let dtype = crate::set_requests::evaluate(&semantics)?["value"]
                    .as_str()
                    .ok_or("missing group key type")?
                    .to_owned();
                let value =
                    self.clone_formula(key_metric.id, &dtype, &json!({"source":raw.source()}))?;
                return self.expression_result(
                    record,
                    &receiver,
                    value,
                    &dtype,
                    "group-key",
                    vec![
                        receiver.cell.clone(),
                        self.formula_input(key_metric.id, &key_metric.returns)?,
                    ],
                    json!(index),
                    None,
                );
            }
        }
        let physical = read(receiver.facade)
            .ok()
            .is_some_and(|v| v["owner"]["physical"] == true || v["kind"] == "Metric");
        if physical
            || record["access"] == "fields"
            || raw.shape == crate::catalog::MetricShape::Struct
        {
            if let Some(field) = raw.fields.get(name) {
                let dtype = crate::catalog::metric_data(*field)?.returns.clone();
                let binding = crate::context::with(|c| c.store.cell_name(&receiver.cell.0, name))?;
                let declaration = binding.as_ref().and_then(|b| b.metadata["facade"].as_u64());
                let field_cell = match binding {
                    Some(binding) => binding.cell,
                    None => self.formula_input(*field, &dtype)?,
                };
                return self.expression_result(
                    record,
                    &receiver,
                    *field,
                    &dtype,
                    "member",
                    vec![receiver.cell.clone(), field_cell],
                    if declaration.is_some() {
                        json!([])
                    } else {
                        json!(name)
                    },
                    declaration,
                );
            }
        }
        let mut projection = self.semantics(receiver.project)?;
        projection["method"] = json!("named_path");
        projection["left"] = json!(receiver.dtype);
        projection["name"] = json!(name);
        let path = crate::set_requests::evaluate(&projection)?["value"].clone();
        if let Some(path) = path.as_array() {
            let mut input = receiver.clone();
            for side in path {
                input = self.project_component(&input, text(side)?, true)?;
            }
            let parent = crate::catalog::metric_data(receiver.raw)?;
            let projected = crate::catalog::metric_data(input.raw)?;
            let mut formula =
                crate::arena::node(projected.formula.ok_or("missing projected formula")?)?;
            formula["field_name"] = json!(name);
            formula["field_parent"] = json!(parent.formula);
            input.raw = self.clone_formula(input.raw, &input.dtype, &json!({"formula":formula}))?;
            return self.expression_result(
                record,
                &input,
                input.raw,
                &input.dtype,
                "member",
                vec![receiver.cell.clone()],
                json!(name),
                None,
            );
        }
        let mut semantics = self.semantics(receiver.project)?;
        let candidates = self.lexical_candidates(record, &receiver)?;
        let lookup_type = if let Some(declaration) = receiver.declaration {
            let syntax = read(declaration)?["syntax"].clone();
            if syntax["identity"] == true || syntax["inverse"] == true && syntax["name"] == "id" {
                key(integer(&syntax["domain"])?)?
            } else {
                receiver.dtype.clone()
            }
        } else {
            receiver.dtype.clone()
        };
        semantics["method"] = json!("resolve");
        semantics["left"] = json!(lookup_type);
        semantics["name"] = json!(name);
        semantics["receiver_metric"] = json!(receiver.raw);
        semantics["declarations"] = json!(candidates);
        semantics["selected_namespaces"] = json!(record["scope"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry.get("namespace_rank").is_some()));
        let fact = if receiver.dimension {
            raw.fields
                .get("__fact")
                .or_else(|| raw.fields.get("id"))
                .copied()
        } else {
            Some(receiver.raw)
        };
        semantics["application"] = json!({"dimension":receiver.dimension,"domain_chain":[lookup_type],"builtins":semantics["builtins"],"fact":fact,"projection":receiver.projection.is_some(),"projection_fields":receiver.projection});
        let response = crate::lookup::evaluate(&semantics)?;
        let resolved = &response["value"]["candidates"];
        if let Some(values) = resolved.as_array().filter(|v| v.len() == 1) {
            let selected = &values[0];
            let id = selected["id"].as_u64().ok_or("invalid member candidate")?;
            let declaration = candidates
                .iter()
                .find(|c| c["id"] == id)
                .ok_or("missing member candidate")?;
            let projected;
            let applied = if response["value"]["applied"].is_object() {
                &response["value"]["applied"]
            } else {
                let path = selected["path"]
                    .as_array()
                    .ok_or("missing member projection")?;
                let mut input = receiver.clone();
                for side in path {
                    input = self.project_component(&input, text(side)?, true)?;
                }
                let mut descriptor = read(integer(&declaration["facade"])?)?;
                descriptor["syntax"]["lifted"] = declaration["lifted"].clone();
                projected = self.apply_declaration(&input, &descriptor["syntax"])?;
                &projected
            };
            if applied.is_object() {
                let native = metric_id(applied)?;
                let dtype = applied["public"]["value"]["returns"]
                    .as_str()
                    .unwrap_or_else(|| declaration["result"].as_str().unwrap());
                let facade = integer(&declaration["facade"])?;
                let cell = self.expression(&json!(facade))?.cell;
                return self.expression_result(
                    record,
                    &receiver,
                    native,
                    dtype,
                    "member",
                    vec![receiver.cell.clone(), cell],
                    selected["path"].clone(),
                    Some(facade),
                );
            }
        }
        if resolved.as_array().is_some_and(|v| v.len() > 1) {
            return Err(format!("ambiguous metric {name}").into());
        }
        let owner = read(receiver.facade)
            .ok()
            .map(|v| v["owner"].clone())
            .unwrap_or(Value::Null);
        let hidden = owner["imported_fields"].is_object() && owner["imported_fields"][name] != true;
        if (hidden || owner["masked_fields"][name] == true)
            && (!candidates.is_empty()
                || raw.fields.contains_key(name)
                || raw.semantic_fields.contains_key(name))
        {
            return Err(if hidden {
                format!("metric {name} is not imported")
            } else {
                format!("no metric {name} in scope")
            }
            .into());
        }
        if let Some(field) = raw
            .fields
            .get(name)
            .or_else(|| raw.semantic_fields.get(name))
        {
            let identity = owner["enumerated"] == true
                && crate::context::with(|c| c.catalog.borrow().plans.get(&raw.plan.unwrap_or(0)))?
                    .is_some_and(|plan| plan.identity.as_deref() == Some(name));
            let dtype = if identity {
                receiver.dtype.clone()
            } else {
                crate::catalog::metric_data(*field)?.returns.clone()
            };
            let field = if identity {
                self.clone_formula(*field, &dtype, &json!({}))?
            } else {
                *field
            };
            return self.expression_result(
                record,
                &receiver,
                field,
                &dtype,
                "member",
                vec![receiver.cell.clone()],
                json!(name),
                None,
            );
        }
        if name == "left" || name == "right" {
            match self.project_component(&receiver, name, false) {
                Ok(input) => {
                    return self.expression_result(
                        record,
                        &input,
                        input.raw,
                        &input.dtype,
                        "member",
                        vec![receiver.cell.clone()],
                        json!(name),
                        None,
                    )
                }
                Err(CoreError::Invalid(_)) => {}
                Err(control) => return Err(control),
            }
        }
        if record["access"] == "fields" {
            return Err(format!("no metric {name} in scope").into());
        }
        for entry in record["scope"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry.get("namespace_rank").is_some())
        {
            let namespace = read(integer(&self.resolve(&entry["reference"])?)?)?;
            if namespace["name"] == name {
                let facade = handle("qualified-member-reference", &(&receiver.cell, name))?;
                let mut value = receiver.clone();
                value.namespace = Some(name.into());
                self.expressions.insert(facade, value);
                self.values
                    .insert(text(&record["ref"])?.into(), json!(facade));
                return Ok(());
            }
        }
        self.method(record, receiver, name, hidden)
    }
    fn method(
        &mut self,
        record: &Value,
        receiver: Expression,
        name: &str,
        hidden: bool,
    ) -> Result<()> {
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let mut storage = storage(&raw.dtype)?;
        if raw.shape == crate::catalog::MetricShape::Row {
            let groups = storage["capabilities"]
                .as_array_mut()
                .ok_or("missing row operation groups")?;
            for group in ["typeql.record", "typeql.row_transform"] {
                if !groups.iter().any(|value| value == group) {
                    groups.push(json!(group));
                }
            }
        }
        let mut temporal = self.semantics(receiver.project)?;
        temporal["method"] = json!("temporal_info");
        temporal["left"] = json!(receiver.dtype);
        let temporal = crate::set_requests::evaluate(&temporal)?["value"].clone();
        let available = crate::operations::evaluate(
            &json!({"method":"interface","groups":storage["capabilities"],"shape":raw.shape,
            "dimension_kind":if receiver.dimension{"dimension"}else{"expression"},"temporal_kind":temporal["kind"]}),
        )?;
        let inverse = name == "inverse" && receiver.declaration.is_some();
        if inverse && read(receiver.declaration.unwrap())?["syntax"]["inverse"] != true {
            return Err("metric is not invertible".into());
        }
        if !inverse
            && !["functions", "common_functions"]
                .iter()
                .flat_map(|key| available[key].as_array().into_iter().flatten())
                .any(|v| v["name"] == name)
        {
            return Err(if hidden {
                format!("metric {name} is not imported")
            } else {
                format!("no metric or operation {name} in scope")
            }
            .into());
        }
        let facade = handle("cell-method-reference", &(receiver.cell.clone(), name))?;
        let type_hash = hash(&json!({"method":name,"receiver":receiver.dtype}))?;
        let cell = complete(
            CellFormula {
                operation: "method".into(),
                inputs: vec![receiver.cell.clone()],
                literals: json!(name),
            },
            type_hash,
            json!({"method":name}),
        )?;
        let dtype = type_facade(
            &receiver.dtype,
            &self.type_facades,
            &self.named_types,
            None,
            &Value::Null,
        )?;
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{
            "value":receiver.raw,"dtype":dtype,"project":if receiver.project==0{None}else{Some(receiver.project)},
            "source":receiver.source,"method_name":name,"method_receiver":receiver.facade,
            "raw_call":read(receiver.facade)?["kind"]=="Metric","components":[]}}),
            false,
        )?;
        let mut method = receiver;
        method.method = Some(name.into());
        method.cell = cell;
        self.expressions.insert(facade, method);
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        Ok(())
    }
    fn literal(&self, argument: &Value, receiver: &Expression) -> Result<(u64, String, CellId)> {
        let semantics = self.semantics(receiver.project)?;
        let carrier = match argument["kind"].as_str().unwrap_or("") {
            "nil" => "Null",
            "boolean" => "Bool",
            "number" => "Number",
            "string" => "String",
            _ => return Err("expected scalar literal".into()),
        };
        let mut dtype = text(&semantics["builtins"][carrier])?.to_owned();
        if let Some(explicit) = argument.get("dtype") {
            dtype = text(&self.resolve(explicit)?)?.into();
        } else if carrier != "Null" {
            dtype=text(&crate::set_requests::evaluate(&json!({"method":"literal","left":dtype,"value":argument["value"],"null":semantics["null"]}))?["value"]["type"])?.into();
        }
        if carrier == "Null" {
            dtype = crate::context::with_sets(|e| {
                e.combine("union", &dtype, text(&semantics["null"])?)
            })?;
        }
        if carrier != "Null"
            && crate::set_requests::evaluate(
                &json!({"method":"accepts_literal","left":dtype,"value":argument["value"],"builtins":semantics["builtins"],"null":semantics["null"]}),
            )?["value"]
                != true
        {
            return Err("literal does not belong to the declared dimension".into());
        }
        let parent = crate::catalog::metric_data(receiver.raw)?;
        let project = if receiver.project == 0 {
            None
        } else {
            Some(integer(&read(receiver.project)?["native_id"])?)
        };
        let mut node = if carrier == "Null" {
            json!({"tag":"null"})
        } else {
            json!({"tag":"literal","value":argument["value"]})
        };
        let temporal = crate::set_requests::evaluate(
            &json!({"method":"temporal_info","left":dtype,"null":semantics["null"],"builtins":semantics["builtins"]}),
        )?;
        if temporal["value"]["kind"] == "instant" && carrier == "String" {
            node = json!({"tag":"call","name":"to_timestamp","arguments":[node]});
        }
        let response = crate::metric_create::evaluate(
            &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":node,"formula":node,
            "metric":{"project_id":project,"shape":"scalar","source":parent.source(),"explicit_returns":true}}),
        )?;
        let input = type_cell(&dtype, &self.named_types)?;
        let cell = complete(
            CellFormula {
                operation: "literal".into(),
                inputs: vec![input.clone()],
                literals: argument["value"].clone(),
            },
            hash(&dtype)?,
            json!({"type":input}),
        )?;
        Ok((integer(&response["id"])?, dtype, cell))
    }
    fn call(&mut self, record: &Value) -> Result<()> {
        let mut callee = self.expression(&record["callee"])?;
        let mut arguments = record["arguments"]
            .as_array()
            .ok_or("missing call arguments")?
            .clone();
        let mut inputs = vec![callee.cell.clone()];
        if let Some(builtin) = record["builtin"].as_str() {
            let formula = self.argument_formula(&Value::Array(arguments.clone()), &mut inputs)?;
            let mut args = Vec::new();
            for argument in &arguments {
                args.push(if let Some(reference) = argument.get("reference") {
                    json!({"handle":self.expression(reference)?.raw})
                } else if argument.get("dtype").is_some() {
                    json!({"handle":self.literal(argument, &callee)?.0})
                } else {
                    argument.clone()
                });
            }
            let options = self.resolve(&record["options"])?;
            let mut semantics = self.semantics(callee.project)?;
            semantics["left"] = json!(callee.dtype);
            let response =
                crate::metric_operation::evaluate(&json!({"name":builtin,"receiver":callee.raw,
                "arguments":args,"options":options,"semantics":semantics}))?;
            let raw = metric_id(&response)?;
            let dtype = crate::catalog::metric_data(raw)?.returns.clone();
            return self.expression_result(
                record,
                &callee,
                raw,
                &dtype,
                "call",
                inputs,
                json!({"builtin":builtin,"arguments":formula,"options":options}),
                None,
            );
        }
        if let Some(method) = callee.method.clone() {
            let name = method.as_str();
            let first = arguments
                .first()
                .and_then(|v| v.get("reference"))
                .map(|v| self.resolve(v))
                .transpose()?
                .as_ref()
                .and_then(Value::as_u64);
            if first == Some(callee.facade)
                || first
                    .and_then(|id| self.expression(&json!(id)).ok())
                    .is_some_and(|value| value.namespace.is_some() && value.facade == callee.facade)
            {
                arguments.remove(0);
            }
            let formula_arguments =
                self.argument_formula(&Value::Array(arguments.clone()), &mut inputs)?;
            if name == "inverse" {
                return self.inverse_call(record, &callee, &arguments, inputs, formula_arguments);
            }
            if name == "keys" {
                return self.keys_call(record, &callee, &arguments, inputs, formula_arguments);
            }
            if name == "isin" {
                let argument = arguments.first().ok_or("isin expects a candidate set")?;
                let parent = crate::catalog::metric_data(callee.raw)?;
                let mut semantics = self.semantics(callee.project)?;
                semantics["left"] = json!(callee.dtype);
                semantics["project"] = read(callee.project)?["native_id"].clone();
                let mut parents = vec![callee.raw];
                let mut refined = None;
                let expression = if let Some(dimension) = argument
                    .get("dimension")
                    .filter(|_| argument["reference"].is_null())
                {
                    let target = self.resolve(dimension)?;
                    semantics["right"] = target.clone();
                    refined = Some(crate::context::with_sets(|e| {
                        e.combine("intersection", &callee.dtype, text(&target)?)
                    })?);
                    crate::lowering::membership(&semantics, json!(parent.expression))?
                } else if let Some(reference) = argument.get("reference") {
                    let candidate = self.expression(reference)?;
                    let mut raw = crate::catalog::metric_data(candidate.raw)?;
                    if raw.shape == crate::catalog::MetricShape::Row {
                        let fields=raw.ordered_fields.iter().map(|id| {
                            let field=crate::catalog::metric_data(*id)?;
                            Ok(json!({"unique":field.unique,"physical_unique":field.annotations.physical.as_ref().map(|p|p.unique),"key":crate::arena::keys(&[json!(field.formula)])?[0]}))
                        }).collect::<Result<Vec<_>>>()?;
                        let index = integer(&crate::metrics::evaluate(
                            &json!({"method":"unique_identity","name":"isin","shape":"row","fields":fields}),
                        )?)?;
                        raw = crate::catalog::metric_data(raw.ordered_fields[index as usize - 1])?;
                    }
                    parents.push(raw.id);
                    refined = Some(crate::context::with_sets(|e| {
                        e.combine("intersection", &callee.dtype, &candidate.dtype)
                    })?);
                    if raw.source_id != parent.source_id
                        && crate::context::with(|c| c.catalog.borrow().sources.key(raw.source_id))?
                            != "unit"
                    {
                        json!({"tag":"in_query","value":parent.expression,"candidate":raw.expression,"candidate_source":raw.source()})
                    } else {
                        json!({"tag":"in","value":parent.expression,"candidates":[raw.expression],"value_kind":storage(&parent.dtype)?["kind"]})
                    }
                } else {
                    let entries = argument["entries"]
                        .as_object()
                        .ok_or("isin expects an array, tq.keys(mapping), or parameter metric")?;
                    let mut values = Vec::new();
                    for index in 1..=entries.len() {
                        let value = entries
                            .get(&format!("n:{index}"))
                            .ok_or("isin candidates must be an array")?;
                        let raw = if let Some(reference) = value.get("reference") {
                            self.expression(reference)?.raw
                        } else {
                            self.literal(value, &callee)?.0
                        };
                        parents.push(raw);
                        values.push(crate::catalog::metric_data(raw)?.expression);
                    }
                    json!({"tag":"in","value":parent.expression,"candidates":values,"value_kind":storage(&parent.dtype)?["kind"]})
                };
                let dtype = text(&semantics["builtins"]["Bool"])?.to_owned();
                let refinements = if let Some(subtype) = refined {
                    json!([{"target":crate::arena::keys(&[json!(parent.formula)])?[0],"subtype":subtype,"preserve_null":false}])
                } else {
                    json!([])
                };
                let response = crate::metric_create::evaluate(
                    &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":expression,"formula":expression,
                    "metric":{"project_id":parent.project_id,"shape":"scalar","source":parent.source(),"explicit_returns":true,"nullable":false,"parents":parents,"true_refinements":refinements}}),
                )?;
                return self.expression_result(
                    record,
                    &callee,
                    metric_id(&response)?,
                    &dtype,
                    "call",
                    inputs,
                    json!({"method":name,"arguments":formula_arguments}),
                    None,
                );
            }
            if name == "parameter" {
                let name = text(&arguments.first().ok_or("parameter needs a name")?["value"])?;
                if name.is_empty()
                    || !name.chars().enumerate().all(|(i, c)| {
                        c == '_' || c.is_ascii_alphabetic() || i > 0 && c.is_ascii_digit()
                    })
                {
                    return Err("parameter name must be a SQL identifier".into());
                }
                let description = text(
                    &arguments
                        .get(1)
                        .ok_or("parameter description must be a non-empty string")?["value"],
                )?;
                if description.is_empty() {
                    return Err("parameter description must be a non-empty string".into());
                }
                let expression = json!({"tag":"parameter","name":name,"description":description,"value_type":read(type_facade(&callee.dtype,&self.type_facades,&self.named_types,None,&Value::Null)?)?["name"]});
                let raw=self.clone_formula(callee.raw,&callee.dtype,&json!({"expression":expression,"formula":expression,"name":name,"doc":description}))?;
                return self.expression_result(
                    record,
                    &callee,
                    raw,
                    &callee.dtype,
                    "call",
                    inputs,
                    json!({"method":"parameter","name":name}),
                    None,
                );
            }
            if name == "semantic_subtype" {
                let target = self.expression(
                    &arguments
                        .first()
                        .ok_or("semantic_subtype target is missing")?["reference"],
                )?;
                let subtype = arguments
                    .get(1)
                    .ok_or("semantic_subtype expects a TypeQL type or base model")?;
                let subtype = if let Some(value) = subtype.get("dimension") {
                    self.resolve(value)?
                } else {
                    json!(self.expression(&subtype["reference"])?.dtype)
                };
                let subtype = crate::context::with_sets(|e| {
                    e.combine("intersection", &target.dtype, text(&subtype)?)
                })?;
                if crate::context::with_sets(|e| e.is_empty(&subtype))? {
                    return Err("not a semantic subtype of target".into());
                }
                let original = crate::catalog::metric_data(callee.raw)?;
                let mut refinements = serde_json::to_value(&original.true_refinements)
                    .map_err(|e| CoreError::Invalid(e.to_string()))?;
                refinements.as_array_mut().unwrap().push(json!({"target":crate::arena::keys(&[json!(crate::catalog::metric_data(target.raw)?.formula)])?[0],"subtype":subtype,
                    "preserve_null":arguments.get(2).map(|v|v["entries"]["s:preserve_null"]["value"]!=false).unwrap_or(true)}));
                let raw = self.clone_formula(
                    callee.raw,
                    &callee.dtype,
                    &json!({"true_refinements":refinements}),
                )?;
                return self.expression_result(
                    record,
                    &callee,
                    raw,
                    &callee.dtype,
                    "call",
                    inputs,
                    json!({"method":name,"arguments":formula_arguments}),
                    None,
                );
            }
            if matches!(name, "named" | "doc" | "materialized_as") {
                return self.presentation_call(
                    record,
                    &callee,
                    &arguments,
                    inputs,
                    formula_arguments,
                );
            }
            if name == "at" || name == "asof" {
                return self.relation_call(record, &callee, &arguments, inputs, formula_arguments);
            }
            let mut temporal = self.semantics(callee.project)?;
            temporal["method"] = json!("temporal_method");
            temporal["left"] = json!(callee.dtype);
            temporal["name"] = json!(name);
            let temporal = crate::set_requests::evaluate(&temporal)?["value"].clone();
            if temporal.is_object() {
                let (raw, dtype) = if temporal["action"] == "identity" {
                    (callee.raw, callee.dtype.clone())
                } else {
                    let dtype = text(&temporal["type"])?.to_owned();
                    let raw = if temporal["action"] == "round" {
                        let mut semantics = self.semantics(callee.project)?;
                        semantics["left"] = json!(callee.dtype);
                        metric_id(&crate::metric_operation::evaluate(
                            &json!({"name":"call","receiver":callee.raw,"arguments":[],"options":{"call":temporal["call"],"returns":dtype},"semantics":semantics}),
                        )?)?
                    } else {
                        self.clone_formula(callee.raw, &dtype, &Value::Null)?
                    };
                    (raw, dtype)
                };
                return self.expression_result(
                    record,
                    &callee,
                    raw,
                    &dtype,
                    "call",
                    inputs,
                    json!({"method":name,"arguments":formula_arguments}),
                    None,
                );
            }
            if matches!(
                name,
                "filter" | "assign" | "select" | "drop" | "rename" | "alias" | "nest"
            ) {
                return self.row_call(record, &callee, &arguments, inputs, formula_arguments);
            }
            if name == "literal" {
                let mut literal = arguments
                    .first()
                    .cloned()
                    .unwrap_or(json!({"kind":"nil","value":null}));
                if let Some(dimension) = arguments.get(1).and_then(|v| v.get("dimension")) {
                    literal["dtype"] = self.resolve(dimension)?;
                }
                let (raw, dtype, _) = self.literal(&literal, &callee)?;
                return self.expression_result(
                    record,
                    &callee,
                    raw,
                    &dtype,
                    "call",
                    inputs,
                    json!({"method":name,"arguments":formula_arguments}),
                    None,
                );
            }
            if name == "as_type" {
                let argument = arguments.first().ok_or("as_type expects a dimension")?;
                let target = if let Some(dimension) = argument.get("dimension") {
                    self.resolve(dimension)?
                } else if let Some(reference) = argument.get("reference") {
                    json!(self.expression(reference)?.dtype)
                } else {
                    return Err("as_type expects a dimension".into());
                };
                let mut semantics = self.semantics(callee.project)?;
                semantics["method"] = json!("cast_type");
                semantics["left"] = json!(callee.dtype);
                semantics["right"] = target.clone();
                if let Some(reference) = argument.get("reference") {
                    let spec = read(integer(&self.resolve(reference)?)?)?;
                    semantics["declared_parent"] = json!(spec["owner"]["declared_parent"].is_u64());
                    semantics["target_name"] = spec["name"].clone();
                }
                let dtype = crate::set_requests::evaluate(&semantics)?["value"]
                    .as_str()
                    .ok_or("missing cast result")?
                    .to_owned();
                let raw = self.clone_formula(callee.raw, &dtype, &Value::Null)?;
                return self.expression_result(
                    record,
                    &callee,
                    raw,
                    &dtype,
                    "call",
                    inputs,
                    json!({"method":name,"arguments":formula_arguments}),
                    None,
                );
            }
            let mut args = Vec::new();
            let parent = crate::catalog::metric_data(callee.raw)?;
            if crate::context::with(|c| c.catalog.borrow().sources.key(parent.source_id))? == "unit"
            {
                for reference in arguments.iter().filter_map(|a| a.get("reference")) {
                    let peer = self.expression(reference)?;
                    let raw = crate::catalog::metric_data(peer.raw)?;
                    if crate::context::with(|c| c.catalog.borrow().sources.key(raw.source_id))?
                        != "unit"
                    {
                        callee.raw = self.clone_formula(
                            callee.raw,
                            &callee.dtype,
                            &json!({"source":raw.source(),"project_id":raw.project_id}),
                        )?;
                        break;
                    }
                }
            }
            let grouping = matches!(name, "sum" | "avg" | "min" | "max" | "count" | "uniq");
            let supplied = if grouping {
                fn flatten(graph: &Graph, value: &Value, out: &mut Vec<Value>) -> Result<()> {
                    if value["kind"] == "nil" || value.is_null() {
                        return Ok(());
                    }
                    if let Some(reference) = value.get("reference") {
                        let expression = graph.expression(reference)?;
                        let raw = crate::catalog::metric_data(expression.raw)?;
                        if raw.shape == crate::catalog::MetricShape::Pair {
                            for id in &raw.annotations.components {
                                out.push(json!({"handle":id}));
                            }
                        } else if expression.dimension {
                            out.push(json!({"handle":raw.fields.get("__fact").or_else(||raw.fields.get("id")).ok_or("aggregation dimension needs an identity")?}));
                        } else {
                            out.push(value.clone());
                        }
                        return Ok(());
                    }
                    if value["kind"] == "table" {
                        let entries = value["entries"]
                            .as_object()
                            .ok_or("invalid aggregation dimensions")?;
                        for index in 1..=entries.len() {
                            flatten(
                                graph,
                                entries
                                    .get(&format!("n:{index}"))
                                    .ok_or("aggregation dimensions must be an array")?,
                                out,
                            )?;
                        }
                        return Ok(());
                    }
                    Err("aggregation dimension must be a metric, pair, or array".into())
                }
                let mut dimensions = Vec::new();
                if let Some(options) = arguments.first() {
                    flatten(self, &options["entries"]["s:by"], &mut dimensions)?;
                }
                dimensions
            } else {
                arguments.clone()
            };
            if name == "count"
                && crate::catalog::metric_data(callee.raw)?.shape
                    == crate::catalog::MetricShape::Row
            {
                let (raw, _, _) = self.literal(&json!({"kind":"number","value":1}), &callee)?;
                callee.raw = raw;
            }
            for arg in &supplied {
                if arg["handle"].is_u64() {
                    args.push(arg.clone());
                } else if let Some(reference) = arg.get("reference") {
                    let value = self.expression(reference)?;
                    args.push(json!({"handle":value.raw}));
                } else if arg.get("dtype").is_some() {
                    args.push(json!({"handle":self.literal(arg,&callee)?.0}));
                } else {
                    args.push(json!({"kind":arg["kind"],"value":arg["value"]}));
                }
            }
            let mut semantics = self.semantics(callee.project)?;
            semantics["left"] = json!(callee.dtype);
            let kind = storage(&callee.dtype)?["kind"]
                .as_str()
                .unwrap_or("any")
                .to_owned();
            if name == "contains" && kind != "string" {
                if crate::arena::node(parent.expression.ok_or("missing parameter expression")?)?
                    ["tag"]
                    != "parameter"
                {
                    return Err("temporal :contains() expects a parameter metric".into());
                }
                let argument = arguments
                    .first()
                    .ok_or("temporal contains needs a candidate")?;
                let raw = if let Some(reference) = argument.get("reference") {
                    self.expression(reference)?.raw
                } else {
                    self.literal(argument, &callee)?.0
                };
                let candidate = crate::catalog::metric_data(raw)?;
                if !matches!(
                    storage(&candidate.dtype)?["kind"].as_str(),
                    Some("datetime" | "date" | "time" | "month" | "year")
                ) {
                    return Err("temporal contains expects a temporal metric".into());
                }
                let dtype = text(&semantics["builtins"]["Bool"])?.to_owned();
                let expression = json!({"tag":"range_contains","parameter":parent.expression,"value":candidate.expression});
                let result = crate::metric_create::evaluate(
                    &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},
                    "expression":expression,"formula":expression,"metric":{"project_id":parent.project_id,"shape":"scalar","source":parent.source(),"explicit_returns":true,"parents":[parent.id,raw]}}),
                )?;
                return self.expression_result(
                    record,
                    &callee,
                    metric_id(&result)?,
                    &dtype,
                    "call",
                    inputs,
                    json!({"method":name,"arguments":formula_arguments}),
                    None,
                );
            }
            let (operation, options) = match name {
                "eq" => ("compare", json!({"operator":"="})),
                "ne" => ("compare", json!({"operator":"<>"})),
                "lt" => ("compare", json!({"operator":"<"})),
                "lte" => ("compare", json!({"operator":"<="})),
                "gt" => ("compare", json!({"operator":">"})),
                "gte" => ("compare", json!({"operator":">="})),
                "and_" => ("boolean", json!({"operator":"AND"})),
                "or_" => ("boolean", json!({"operator":"OR"})),
                "not_" => ("unary", json!({"operator":"NOT"})),
                "is_null" => ("null_check", json!({"negated":false})),
                "is_not_null" => ("null_check", json!({"negated":true})),
                "coalesce" => ("coalesce", json!({})),
                "where" => ("where", json!({})),
                "choose" => ("choose", json!({})),
                "min" | "max" | "sum" | "avg" | "count" | "uniq" => {
                    ("aggregate", json!({"aggregate":name}))
                }
                "round" => {
                    if args.is_empty() || args[0]["kind"] == "nil" {
                        args = vec![json!({"kind":"number","value":0})];
                    }
                    ("call", json!({"call":"round"}))
                }
                "lower" | "upper" | "floor" | "ceil" | "abs" | "contains" => {
                    ("call", json!({"call":name}))
                }
                "strip" => ("call", json!({"call":"trim"})),
                "substring" => ("call", json!({"call":"substring"})),
                "regexp_like" => ("call", json!({"call":"regexp_like"})),
                "split_part" => ("call", json!({"call":"split_part"})),
                "to_string" => (
                    "call",
                    json!({"call":if args.is_empty(){"cast_string"}else{"to_varchar"}}),
                ),
                "to_number" => (
                    "call",
                    json!({"call":match kind.as_str(){"string"=>"to_number","year"=>"year",_=>"cast_number"}}),
                ),
                "to_boolean" => ("call", json!({"call":"cast_boolean"})),
                "to_datetime" | "to_date" | "to_time" => {
                    let call = if kind == "string" {
                        args = arguments
                            .first()
                            .and_then(|a| a["entries"].get("s:format"))
                            .filter(|v| v["kind"] != "nil")
                            .cloned()
                            .into_iter()
                            .collect();
                        match name {
                            "to_datetime" => "to_timestamp",
                            "to_date" => "to_date",
                            _ => "to_time",
                        }
                    } else if name == "to_datetime" && kind == "number" {
                        let option = arguments
                            .first()
                            .ok_or("to_datetime requires unit = 'second' or 'millisecond'")?;
                        let unit = if option["kind"] == "table" {
                            &option["entries"]["s:unit"]["value"]
                        } else {
                            &option["value"]
                        };
                        match unit.as_str() {
                            Some("second") => {}
                            Some("millisecond") => {
                                let mut division = semantics.clone();
                                division["right"] = semantics["builtins"]["Number"].clone();
                                division["operator"] = json!("/");
                                division["integer"] = semantics["builtins"]["Integer"].clone();
                                callee.raw = metric_id(&crate::lowering::binary(
                                    &json!({"semantics":division,"operator":"/","left":{"handle":callee.raw},"right":{"kind":"number","literal":1000}}),
                                )?)?;
                            }
                            _ => {
                                return Err(
                                    "to_datetime unit must be 'second' or 'millisecond'".into()
                                )
                            }
                        }
                        args.clear();
                        "to_timestamp_tz"
                    } else {
                        args.clear();
                        match name {
                            "to_datetime" => "cast_timestamp",
                            "to_date" => "cast_date",
                            _ => "cast_time",
                        }
                    };
                    ("call", json!({"call":call}))
                }
                "to_hour" => ("call", json!({"call":"hour"})),
                "to_timezone" => {
                    if arguments
                        .first()
                        .and_then(|v| v["value"].as_str())
                        .is_none_or(str::is_empty)
                    {
                        return Err("to_timezone expects a non-empty timezone name".into());
                    }
                    ("call", json!({"call":"convert_timezone"}))
                }
                "diff" => {
                    let unit = match arguments.get(1) {
                        None => "day",
                        Some(v) if v["kind"] == "string" => text(&v["value"])?,
                        Some(v) if v["kind"] == "table" => {
                            v["entries"]["s:unit"]["value"].as_str().unwrap_or("day")
                        }
                        _ => return Err("diff options must be a unit string or table".into()),
                    };
                    if !matches!(
                        unit,
                        "second"
                            | "minute"
                            | "hour"
                            | "day"
                            | "week"
                            | "month"
                            | "quarter"
                            | "year"
                    ) {
                        return Err(format!("unsupported date difference unit {unit}").into());
                    }
                    let argument = arguments.first().ok_or("diff start is missing")?;
                    let raw = if let Some(reference) = argument.get("reference") {
                        self.expression(reference)?.raw
                    } else {
                        self.literal(argument, &callee)?.0
                    };
                    if !matches!(
                        storage(&crate::catalog::metric_data(raw)?.dtype)?["kind"].as_str(),
                        Some("datetime" | "date" | "time" | "month" | "year")
                    ) {
                        return Err("diff start expects a temporal metric".into());
                    }
                    args = vec![json!({"handle":raw})];
                    ("call", json!({"call":format!("datediff_{unit}")}))
                }
                "cube" => ("cube", json!({})),
                "top" => {
                    let entries = &arguments.first().ok_or("top expects options")?["entries"];
                    args.clear();
                    for name in ["s:by", "s:other"] {
                        let argument = entries
                            .get(name)
                            .cloned()
                            .unwrap_or(json!({"kind":"nil","value":null}));
                        args.push(if let Some(reference) = argument.get("reference") {
                            json!({"handle":self.expression(reference)?.raw})
                        } else {
                            argument
                        });
                    }
                    (
                        "top",
                        json!({"limit":entries["s:limit"]["value"].as_u64().unwrap_or(10)}),
                    )
                }
                "row_number" | "lag" => {
                    let entries = &arguments.first().unwrap_or(&Value::Null)["entries"];
                    let flatten = |value: &Value| -> Result<Vec<Value>> {
                        let values = if value.get("reference").is_some() {
                            vec![value.clone()]
                        } else {
                            value["entries"]
                                .as_object()
                                .into_iter()
                                .flat_map(|e| e.values())
                                .cloned()
                                .collect()
                        };
                        values
                            .iter()
                            .map(|v| Ok(json!({"handle":self.expression(&v["reference"])?.raw})))
                            .collect()
                    };
                    let partition = flatten(&entries["s:partition_by"])?;
                    let ordering = flatten(&entries["s:order_by"])?;
                    args.clear();
                    (
                        "window",
                        json!({"window":name,"partition":partition,"ordering":ordering,"offset":entries["s:offset"]["value"]}),
                    )
                }
                "map" => {
                    let mapping = arguments
                        .first()
                        .and_then(|v| v["entries"].as_object())
                        .ok_or("map expects a mapping")?;
                    let mut pairs = Vec::new();
                    for (key, value) in mapping {
                        let (kind, literal) = if let Some(value) = key.strip_prefix("n:") {
                            (
                                "number",
                                serde_json::from_str::<Value>(value)
                                    .map_err(|_| "invalid map key")?,
                            )
                        } else if let Some(value) = key.strip_prefix("s:") {
                            ("string", json!(value))
                        } else if let Some(value) = key.strip_prefix("b:") {
                            ("boolean", json!(value == "true"))
                        } else {
                            return Err("invalid map key".into());
                        };
                        let value = if let Some(reference) = value.get("reference") {
                            json!({"handle":self.expression(reference)?.raw})
                        } else {
                            value.clone()
                        };
                        pairs.push(json!({"key":{"kind":kind,"value":literal},"value":value}));
                    }
                    let default = arguments
                        .get(1)
                        .and_then(|v| v["entries"].get("s:default"))
                        .cloned()
                        .unwrap_or(json!({"kind":"nil","value":null}));
                    let default = if let Some(reference) = default.get("reference") {
                        json!({"handle":self.expression(reference)?.raw})
                    } else {
                        default
                    };
                    args.clear();
                    ("map", json!({"mapping":pairs,"default":default}))
                }
                _ => return Err(format!("unimplemented method {name}").into()),
            };
            let public_args = arguments
                .iter()
                .filter_map(|v| {
                    if let Some(reference) = v.get("reference") {
                        self.expression(reference)
                            .ok()
                            .map(|e| json!({"type":e.dtype}))
                    } else if let Some(dtype) = v.get("dtype") {
                        self.resolve(dtype).ok().map(|key| json!({"type":key}))
                    } else if matches!(
                        v["kind"].as_str(),
                        Some("nil" | "boolean" | "number" | "string")
                    ) {
                        Some(json!({"kind":v["kind"],"value":v["value"]}))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            let response = crate::metric_operation::evaluate(
                &json!({"name":operation,"receiver":callee.raw,"arguments":args,"options":options,"semantics":semantics,
                "public":{"receiver":callee.dtype,"name":name,"arguments":public_args,"precision":if name=="round"{arguments.first().map(|a|a["value"].clone()).unwrap_or(json!(0))}else{Value::Null}}}),
            )?;
            let raw = integer(&response["id"])?;
            let dtype = response["public"]["value"]["returns"]
                .as_str()
                .unwrap_or(&callee.dtype);
            return self.expression_result(
                record,
                &callee,
                raw,
                dtype,
                "call",
                inputs,
                json!({"method":name,"arguments":formula_arguments}),
                None,
            );
        }
        let declaration = callee.declaration.ok_or("expression is not callable")?;
        let spec = read(declaration)?;
        let syntax = &spec["syntax"];
        let domain = self.expression(&syntax["domain"])?;
        if arguments.len() != 1 {
            return Err("metric application expects one argument".into());
        }
        if arguments[0]["kind"] == "nil" {
            let (raw, dtype, cell) = self.literal(&arguments[0], &domain)?;
            inputs.push(cell);
            return self.expression_result(
                record,
                &domain,
                raw,
                &dtype,
                "apply",
                inputs,
                Value::Null,
                Some(declaration),
            );
        }
        let receiver = if let Some(reference) = arguments[0].get("reference") {
            self.expression(reference)?
        } else {
            return Err("metric application expects a symbolic receiver".into());
        };
        let mut semantics = self.semantics(callee.project)?;
        semantics["method"] = json!("application");
        semantics["left"] = json!(receiver.dtype);
        semantics["domain"] = json!(domain.dtype);
        semantics["result"] = json!(callee.dtype);
        semantics["domain_chain"] = json!([receiver.dtype]);
        semantics["dimension"] = json!(receiver.dimension);
        semantics["identity"] = syntax["identity"].clone();
        semantics["formula"] = syntax["formula"].clone();
        let raw_receiver = crate::catalog::metric_data(receiver.raw)?;
        let raw_domain = crate::catalog::metric_data(domain.raw)?;
        let fact = if receiver.dimension {
            raw_receiver
                .fields
                .get("__fact")
                .or_else(|| raw_receiver.fields.get("id"))
                .copied()
        } else {
            Some(receiver.raw)
        };
        let response = crate::lowering::apply(
            &json!({"semantics":semantics,"project":read(callee.project)?["native_id"],"receiver":receiver.raw,"value":callee.raw,
            "domain":domain.raw,"fact":fact,"internal":syntax["internal"],"name":syntax["name"],"source_type":raw_domain.source(),"graph":{"version":1,"arena":true,"plans":[],"source":{"tag":"unit"}}}),
        )?;
        let raw = metric_id(&response)?;
        inputs.push(receiver.cell.clone());
        self.expression_result(
            record,
            &receiver,
            raw,
            &callee.dtype,
            "apply",
            inputs,
            Value::Null,
            Some(declaration),
        )
    }
    fn formula_declaration(&mut self, record: &Value) -> Result<()> {
        let domain = self.expression(&record["domain"])?;
        let body = if let Some(reference) = record["formula"].get("reference") {
            self.expression(reference)?
        } else {
            let (raw, dtype, cell) = self.literal(&record["formula"], &domain)?;
            Expression {
                raw,
                dtype,
                cell,
                ..domain.clone()
            }
        };
        let returns = record.get("returns").map(|v| self.resolve(v)).transpose()?;
        let dtype = returns
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or(&body.dtype);
        if !crate::context::with_sets(|e| e.subtype(&body.dtype, dtype))? {
            return Err("metric formula has incompatible result type".into());
        }
        let null = self.semantics(domain.project)?["null"].clone();
        if record["unique"] == true
            && !crate::context::with_sets(|e| e.disjoint(dtype, text(&null)?))?
        {
            return Err("invertible metric cannot return null on its domain".into());
        }
        let result = type_cell(dtype, &self.named_types)?;
        let type_hash = crate::context::with(|c| c.store.cell_result(&result))?
            .ok_or(CoreError::Preparing)?
            .type_hash;
        let cell = complete(
            CellFormula {
                operation: "formula".into(),
                inputs: vec![domain.cell.clone(), body.cell, result.clone()],
                literals: json!({"unique":record["unique"]==true}),
            },
            type_hash,
            json!({"type":result}),
        )?;
        let name = text(&record["name"])?;
        let facade = handle("cell-formula-facade", &(&cell, name, &record["location"]))?;
        let native = handle("cell-formula-declaration", &(&cell, name))?;
        let project = integer(&read(domain.project)?["native_id"])?;
        let proposed = self.legacy_symbol(&format!("m0_{name}"), &json!(project));
        let internal = source_symbol(&cell, &proposed)?;
        let dtype_facade = type_facade(
            dtype,
            &self.type_facades,
            &self.named_types,
            None,
            &Value::Null,
        )?;
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{
            "value":body.raw,"dtype":dtype_facade,"project":domain.project,"source":domain.facade,"domain":domain.facade,"native_id":native,
            "name":name,"internal":internal,"doc":record["doc"],"definition":record["location"],"declaration":true,"identity":false,"inverse":record["unique"]==true,"formula":true,"components":[]}}),
            false,
        )?;
        let raw_domain = crate::catalog::metric_data(domain.raw)?;
        crate::catalog::evaluate(
            &json!({"method":"register","declarations":[{"id":native,"project":project,"name":name,"domain":domain.dtype,"result":dtype,
            "definition":record["location"],"doc":record["doc"],"identity":false,"application":{"value":body.raw,"domain":domain.raw,"internal":internal,"formula":true,"identity":false,
            "source_type":raw_domain.source(),"graph":{"version":1,"arena":true,"plans":[],"source":{"tag":"unit"}}}}]}),
        )?;
        crate::context::with(|c| {
            c.store.cell_bind(&domain.cell.0,name,&CellName{cell:cell.clone(),metadata:json!({"facade":facade,"definition":record["location"],"doc":record["doc"],"returns":dtype})})
        })?;
        let owner = self.projects.get_mut("").ok_or("unknown formula project")?;
        owner
            .inherited_declarations
            .insert(native.to_string(), facade);
        self.pending_projects.insert(String::new());
        self.cells.insert(facade, cell.clone());
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        self.values
            .insert(format!("{}:native", text(&record["ref"])?), json!(native));
        self.expressions.insert(
            facade,
            Expression {
                facade,
                cell,
                raw: body.raw,
                dtype: dtype.into(),
                project: domain.project,
                source: Some(domain.facade),
                declaration: Some(facade),
                dimension: false,
                method: None,
                namespace: None,
                projection: None,
            },
        );
        self.projections
            .insert(facade, text(&record["ref"])?.into());
        Ok(())
    }
}
