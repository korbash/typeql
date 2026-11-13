//! Formula cell results and native facade metadata.
use super::*;
pub(super) fn hash(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::storage::canonical_key(value)?)
    ))
}
pub(super) fn integer(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| format!("missing graph handle: {value}").into())
}
pub(super) fn text<'a>(value: &'a Value) -> Result<&'a str> {
    value
        .as_str()
        .ok_or_else(|| "missing graph reference".into())
}
pub(super) fn handle(kind: &str, value: &impl serde::Serialize) -> Result<u64> {
    crate::context::with(|c| c.store.intern_handle(kind, value))
}
pub(super) fn source_symbol(cell: &CellId, proposed: &str) -> Result<String> {
    let owner = handle("cell-sql-symbol", cell)?;
    let value = crate::context::with(|c| {
        c.store
            .evaluate(&json!({"method":"source_symbol","owner":owner,"proposed":proposed}))
    })?;
    Ok(text(&value)?.into())
}
pub(super) fn definition(id: u64, value: Value, container: bool) -> Result<()> {
    let partial = value["kind"] == "Project";
    crate::context::with(|c| {
        c.store.evaluate(&json!({"method":"definition_put","id":id,"definition":value,"reference_only":container,"partial":partial}))
    })?;
    Ok(())
}
pub(super) fn scalar(key: &str, null: &str) -> Value {
    json!({"method":"scalar_result","left":key,"null":(null)})
}
pub(super) fn storage(key: &str) -> Result<Value> {
    Ok(crate::set_requests::evaluate(&json!({"method":"storage","left":key}))?["value"].clone())
}
pub(super) fn metric(
    project: u64,
    plan: u64,
    name: &str,
    returns: &str,
    null: &str,
    shape: &str,
    fields: &BTreeMap<String, u64>,
    location: &Value,
    doc: &Value,
    unique: bool,
    unused: bool,
) -> Result<u64> {
    let expression = if shape == "row" {
        json!({"tag":"record","plan":plan})
    } else {
        json!({"tag":"field","plan":plan,"name":name})
    };
    let result = crate::metric_create::evaluate(&json!({
        "scalar":scalar(returns,null),"expression":expression,"formula":expression,
        "metric":{"project_id":project,"shape":shape,"source":{"tag":"plan","id":plan,"dependency_tag":"model"},
        "unused":unused,"plan":if shape=="row"{Some(plan)}else{None},"name":name,"doc":doc,"unique":unique,
        "explicit_returns":true,"fields":fields,"ordered_fields":fields.values().collect::<Vec<_>>(),
        "annotations":{"definition":null,"source_definition":location}}
    }))?;
    integer(&result["id"])
}
pub(super) fn complete(formula: CellFormula, type_hash: String, value: Value) -> Result<CellId> {
    crate::context::with(|c| {
        let id = c.store.cell_put(&formula)?;
        c.store
            .cell_complete(&id, &CellResult { type_hash, value })?;
        Ok(id)
    })
}
pub(super) fn cell_type_hash(cell: &CellId) -> Result<String> {
    crate::context::with(|c| c.store.cell_result(cell))?
        .map(|result| result.type_hash)
        .ok_or(CoreError::Preparing)
}
pub(super) fn inferred_type_hash(key: &str, named: &BTreeMap<String, CellId>) -> Result<String> {
    cell_type_hash(&type_cell(key, named)?)
}
pub(super) fn bind_declaration(
    bindings: &mut BTreeMap<u64, Vec<Value>>,
    scope: &str,
    name: &str,
    cell: &CellId,
    facade: u64,
    declaration: u64,
    record: &Value,
    returns: &str,
) -> Result<()> {
    let declarations = bindings.entry(facade).or_default();
    declarations.push(
        json!({"reference":record["ref"],"definition":record["location"],"doc":record["doc"]}),
    );
    let metadata = declarations
        .iter()
        .map(|binding| json!({"definition":binding["definition"],"doc":binding["doc"]}))
        .collect::<Vec<_>>();
    crate::context::with(|c| {
        c.store.cell_bind(scope, name, &CellName {
        cell:cell.clone(), metadata:json!({"facade":facade,"declaration":declaration,"definition":record["location"],"doc":record["doc"],"returns":returns,"bindings":metadata})
    })
    })
}
pub(super) fn shape_type_hash(formula: &CellFormula) -> Result<String> {
    let inputs = formula
        .inputs
        .iter()
        .map(cell_type_hash)
        .collect::<Result<Vec<_>>>()?;
    hash(&(&formula.operation, inputs, &formula.literals))
}
pub(super) fn type_cell(key: &str, named: &BTreeMap<String, CellId>) -> Result<CellId> {
    if let Some(cell) = named.get(key) {
        return Ok(cell.clone());
    }
    let node = crate::context::with_sets(|e| e.node(key))?;
    let mut data =
        serde_json::to_value(node.as_ref()).map_err(|e| CoreError::Internal(e.to_string()))?;
    data.as_object_mut().unwrap().remove("key");
    if node.tag != "atom" {
        data.as_object_mut().unwrap().remove("name");
        data.as_object_mut().unwrap().remove("namespace");
    }
    let mut inputs = Vec::new();
    for name in ["parent", "left", "right", "primitive"] {
        // Atom primitives are storage tags; literal primitives are type keys.
        if node.tag == "atom" && name == "primitive" {
            continue;
        }
        let key = data[name].as_str().unwrap_or("").to_owned();
        if !key.is_empty() && crate::context::with_sets(|e| e.node(&key)).is_ok() {
            inputs.push(type_cell(&key, named)?);
            data[name] = json!(inputs.len() - 1);
        }
    }
    if !node.parts.is_empty() {
        data["parts"] = json!((0..node.parts.len())
            .map(|i| i + inputs.len())
            .collect::<Vec<_>>());
        for key in &node.parts {
            inputs.push(type_cell(key, named)?);
        }
    }
    for (index, field) in node.fields.iter().enumerate() {
        inputs.push(type_cell(&field.dtype, named)?);
        data["fields"][index]["type"] = json!(inputs.len() - 1);
    }
    let input_types = crate::context::with(|c| {
        inputs
            .iter()
            .map(|input| {
                c.store
                    .cell_result(input)?
                    .map(|r| r.type_hash)
                    .ok_or(CoreError::Preparing)
            })
            .collect::<Result<Vec<_>>>()
    })?;
    let value = json!({"shape":data,"inputs":input_types});
    let type_hash = hash(&value)?;
    let formula = CellFormula {
        operation: "set".into(),
        inputs,
        literals: data,
    };
    complete(formula, type_hash, value)
}
impl Graph {
    pub(super) fn publish_type(&self, request: &Value) -> Result<Value> {
        let key = text(&request["key"])?;
        let mut named = self.named_types.clone();
        let mut facades = BTreeMap::new();
        // A type key identifies a formula, not a declaration's row/catalogue.
        // Only an explicit origin may contribute declaration metadata.
        if let Some(origin) = request["origin"].as_u64() {
            let body = crate::context::with(|c| c.store.read_definition(origin))?;
            if body["kind"] != "Dimension" || body["key"] != key {
                return Err("type facade origin does not describe this type".into());
            }
            named.insert(key.into(), CellId(text(&body["cell"])?.into()));
            facades.insert(key.into(), origin);
        } else if !named.contains_key(key) {
            for (_, _, binding) in crate::context::with(|c| c.store.cell_names())? {
                if binding.metadata["type"] == key {
                    named.insert(key.into(), binding.cell);
                    break;
                }
            }
        }
        let mut names = request["names"].clone();
        if !names.is_object() {
            names = json!({});
        }
        if !names[key].is_object() {
            names[key] = json!({});
        }
        names[key]["type_only"] = json!(true);
        Ok(json!(type_facade(key, &facades, &named, None, &names)?))
    }
}
pub(super) fn type_facade(
    key: &str,
    facades: &BTreeMap<String, u64>,
    named: &BTreeMap<String, CellId>,
    label: Option<&str>,
    names: &Value,
) -> Result<u64> {
    let node = crate::context::with_sets(|e| e.node(key))?;
    let metadata = &names[key];
    if metadata["type_only"] != true
        && node.name.is_empty()
        && label.is_none()
        && metadata["name"].is_null()
    {
        if let Some(id) = facades.get(key) {
            let body = crate::context::with(|c| c.store.read_definition(*id))?;
            if body["name"].as_str().is_some_and(|name| !name.is_empty()) {
                return Ok(*id);
            }
        }
    }
    let fallback = if node.name.is_empty() {
        let mut labels = BTreeMap::new();
        let mut pending = vec![key.to_owned()];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(key) = pending.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(id) = facades.get(&key) {
                let body = crate::context::with(|c| c.store.read_definition(*id))?;
                if body["named"] == true
                    && body["name"].as_str().is_some_and(|name| !name.is_empty())
                {
                    labels.insert(key.clone(), body["name"].clone());
                }
            }
            let node = crate::context::with_sets(|engine| engine.node(&key))?;
            pending.extend(
                [&node.left, &node.right, &node.parent]
                    .into_iter()
                    .filter(|key| !key.is_empty())
                    .cloned(),
            );
            if node.tag == "literal" && !node.primitive.is_empty() {
                pending.push(node.primitive.clone());
            }
            pending.extend(node.parts.iter().cloned());
            pending.extend(node.fields.iter().map(|field| field.dtype.clone()));
        }
        labels.extend(
            names
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, v)| v["named"] == true)
                .map(|(key, value)| (key.clone(), value["name"].clone())),
        );
        let boolean = crate::context::with(|c| c.store.cell_name("@sdk", "Bool"))?
            .map(|b| b.metadata["key"].clone())
            .unwrap_or(json!("0"));
        if let Some(boolean) = boolean.as_str().filter(|key| *key != "0") {
            labels.entry(boolean.into()).or_insert(json!("Bool"));
        }
        let aliases = labels
            .into_iter()
            .map(|(key, name)| json!({"type":key,"name":name,"rank":1}))
            .collect::<Vec<_>>();
        crate::context::with_sets(|e| {
            Ok(crate::type_presentation::evaluate(
                e,
                &json!({"left":key,"aliases":aliases,"bool":boolean,"names":{}}),
            )?["name"]
                .as_str()
                .unwrap_or("")
                .to_owned())
        })?
    } else {
        node.name.clone()
    };
    let name = label
        .or_else(|| metadata["name"].as_str())
        .unwrap_or(&fallback);
    let origin = facades.get(key).copied();
    if metadata["type_only"] != true && name == node.name {
        if let Some(id) = origin {
            return Ok(id);
        }
    }
    let id = handle("cell-type-facade", &(type_cell(key, named)?, name))?;
    let previous = crate::context::with(|c| {
        c.store
            .load::<_, Value>(crate::storage::Role::Definition, &id)
    })?;
    let keep_shape = previous.is_some() && metadata["components"].is_null();
    let mut body = if let Some(origin) = origin {
        let mut body = crate::context::with(|c| c.store.read_definition(origin))?;
        if keep_shape {
            body["shape"] = previous.as_ref().unwrap()["shape"].clone();
        }
        body
    } else if let Some(previous) = previous {
        previous
    } else {
        let builtin = crate::context::with(|c| c.store.cell_name("@sdk", &node.name))?;
        let metadata = builtin
            .map(|binding| binding.metadata)
            .unwrap_or(Value::Null);
        json!({"kind":"Dimension","key":key,"definition":metadata["definition"],"description":metadata["description"],"owner":null,"metadata":null,"shape":null,"canonical":null,"literal_variants":null})
    };
    if metadata["type_only"] == true {
        body["owner"] = Value::Null;
    }
    body["name"] = json!(name);
    body["cell"] = json!(type_cell(key, named)?);
    body["named"] = metadata["named"]
        .as_bool()
        .map_or_else(|| json!(!node.name.is_empty()), |named| json!(named));
    body["alias"] = metadata["alias"].as_bool().map_or_else(
        || json!(name != node.name && !node.name.is_empty()),
        |alias| json!(alias),
    );
    if metadata["named"] == true && metadata["definition"].is_object() {
        body["definition"] = metadata["definition"].clone();
    }
    for field in ["description", "filtered"] {
        if let Some(value) = metadata.get(field) {
            body[field] = value.clone();
        }
    }
    if metadata["literal_variants"].is_array() {
        body["literal_variants"] = metadata["literal_variants"].clone();
    }
    let component = |key: &str, view: &Value| -> Result<u64> {
        if view.is_object() {
            let mut names = names.clone();
            names[key] = view.clone();
            type_facade(key, facades, named, None, &names)
        } else {
            type_facade(key, facades, named, None, names)
        }
    };
    let components = &metadata["components"];
    if !keep_shape && (body["owner"].is_null() || node.tag == "product" || !node.parts.is_empty()) {
        let mut shape = serde_json::Map::new();
        for (name, key) in [
            (
                if node.tag == "not" {
                    "negated"
                } else {
                    "parent"
                },
                &node.parent,
            ),
            ("left", &node.left),
            ("right", &node.right),
            ("primitive", &node.primitive),
        ] {
            if !key.is_empty() && !(name == "primitive" && node.tag == "atom") {
                shape.insert(name.into(), json!(component(key, &components[name])?));
            }
        }
        if !node.parts.is_empty() {
            shape.insert(
                "parts".into(),
                json!(node
                    .parts
                    .iter()
                    .enumerate()
                    .map(|(index, key)| component(key, &components["parts"][index]))
                    .collect::<Result<Vec<_>>>()?),
            );
        }
        if !node.fields.is_empty() {
            shape.insert("fields".into(), Value::Array(node.fields.iter().map(|field| {
                Ok(json!({"name":field.name,"dtype":component(&field.dtype,&components["fields"][&field.name])?,"path":field.path}))
            }).collect::<Result<Vec<_>>>()?));
        }
        body["shape"] = if shape.is_empty() {
            Value::Null
        } else {
            Value::Object(shape)
        };
    }
    let mut keys = std::collections::BTreeSet::new();
    let mut pending = vec![key.to_owned()];
    while let Some(key) = pending.pop() {
        if !keys.insert(key.clone()) {
            continue;
        }
        let node = crate::context::with_sets(|e| e.node(&key))?;
        pending.extend(
            [&node.parent, &node.left, &node.right]
                .into_iter()
                .filter(|key| !key.is_empty())
                .cloned(),
        );
        if node.tag == "literal" && !node.primitive.is_empty() {
            pending.push(node.primitive.clone());
        }
        pending.extend(node.parts.iter().cloned());
        pending.extend(node.fields.iter().map(|field| field.dtype.clone()));
    }
    body["presentation_keys"] = json!(keys);
    if let Some(origin) = origin.filter(|origin| *origin != id) {
        body["canonical"] = json!(origin);
    }
    definition(id, body, false)?;
    Ok(id)
}

pub(super) fn decode_plans(value: Value) -> Result<Vec<crate::catalog::Plan>> {
    serde_json::from_value(value)
        .map_err(|e| CoreError::Invalid(format!("invalid plan declaration: {e}")))
}
