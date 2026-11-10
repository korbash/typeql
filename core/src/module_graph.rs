//! The module record executor. Legacy requests enter as single-node graphs;
//! declarations enter as ordered notifications from the Lua syntax adapter.
use crate::{
    storage::{CellFormula, CellId, CellName, CellResult},
    CoreError,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, CoreError>;
mod formula_inputs;
mod formulas;
#[cfg(test)]
mod identity_tests;
mod restore;
mod set_sources;

#[derive(Default)]
pub(crate) struct Graph {
    values: BTreeMap<String, Value>,
    projects: BTreeMap<String, Project>,
    pending_dimensions: std::collections::BTreeSet<(String, String, String)>,
    pending_projects: std::collections::BTreeSet<String>,
    cells: BTreeMap<u64, CellId>,
    // Compiler references only; never persisted or included in cell identities.
    projections: BTreeMap<u64, String>,
    projection_declarations: BTreeMap<String, String>,
    declaration_bindings: BTreeMap<u64, Vec<Value>>,
    named_types: BTreeMap<String, CellId>,
    type_facades: BTreeMap<String, u64>,
    failed: BTreeMap<String, CoreError>,
    expressions: BTreeMap<u64, formulas::Expression>,
}
struct Project {
    display_sequence: u64,
    native: u64,
    facade: u64,
    name: String,
    dialect: String,
    dimensions: BTreeMap<String, Dimension>,
    namespaces: BTreeMap<String, Namespace>,
    namespace_order: Vec<String>,
    namespace_facades: BTreeMap<String, u64>,
    inherited_declarations: BTreeMap<String, u64>,
    external_models: BTreeMap<String, u64>,
    materializations: BTreeMap<String, u64>,
    reverse: BTreeMap<String, Value>,
}
struct Namespace {
    native: u64,
    facade: u64,
    name: String,
    members: BTreeMap<String, u64>,
    definitions: BTreeMap<String, Value>,
    imports: Vec<String>,
    presentation: Value,
}
struct Dimension {
    name: String,
    doc: Value,
    source_name: String,
    key: String,
    cell: CellId,
    facade: u64,
    plan: u64,
    row: u64,
    identity: Option<String>,
    alias: bool,
    parent: Option<u64>,
    row_fields: bool,
    representation: u64,
    row_type: String,
    location: Value,
    fields: BTreeMap<String, Field>,
    variants: Vec<BTreeMap<String, String>>,
    constraints: Vec<CellId>,
}
struct Field {
    name: String,
    cell: CellId,
    facade: u64,
    native: u64,
    declaration: u64,
    internal: String,
    returns: String,
    dtype: u64,
    doc: Value,
    unique: bool,
    identity: bool,
    imported: bool,
    unused: bool,
    location: Value,
}
fn hash(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::storage::canonical_key(value)?)
    ))
}
fn integer(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| format!("missing graph handle: {value}").into())
}
fn text<'a>(value: &'a Value) -> Result<&'a str> {
    value
        .as_str()
        .ok_or_else(|| "missing graph reference".into())
}
fn handle(kind: &str, value: &impl serde::Serialize) -> Result<u64> {
    crate::context::with(|c| c.store.identity(kind, value, false))
}
fn source_symbol(cell: &CellId, proposed: &str) -> Result<String> {
    let owner = handle("cell-sql-symbol", cell)?;
    let value = crate::context::with(|c| {
        c.store
            .evaluate(&json!({"method":"source_symbol","owner":owner,"proposed":proposed}))
    })?;
    Ok(text(&value)?.into())
}
fn definition(id: u64, value: Value, container: bool) -> Result<()> {
    let partial = value["kind"] == "Project";
    crate::context::with(|c| {
        c.store.evaluate(&json!({"method":"definition_put","id":id,"definition":value,"reference_only":container,"partial":partial}))
    })?;
    Ok(())
}
fn scalar(key: &str, null: &str) -> Value {
    json!({"method":"scalar_result","left":key,"null":(null)})
}
fn storage(key: &str) -> Result<Value> {
    Ok(crate::set_requests::evaluate(&json!({"method":"storage","left":key}))?["value"].clone())
}
fn metric(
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
fn complete(formula: CellFormula, type_hash: String, value: Value) -> Result<CellId> {
    crate::context::with(|c| {
        let id = c.store.cell_put(&formula)?;
        c.store
            .cell_complete(&id, &CellResult { type_hash, value })?;
        Ok(id)
    })
}
fn cell_type_hash(cell: &CellId) -> Result<String> {
    crate::context::with(|c| c.store.cell_result(cell))?
        .map(|result| result.type_hash)
        .ok_or(CoreError::Preparing)
}
fn inferred_type_hash(key: &str, named: &BTreeMap<String, CellId>) -> Result<String> {
    cell_type_hash(&type_cell(key, named)?)
}
fn bind_declaration(
    bindings: &mut BTreeMap<u64, Vec<Value>>,
    scope: &str,
    name: &str,
    cell: &CellId,
    facade: u64,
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
        cell:cell.clone(), metadata:json!({"facade":facade,"definition":record["location"],"doc":record["doc"],"returns":returns,"bindings":metadata})
    })
    })
}
fn shape_type_hash(formula: &CellFormula) -> Result<String> {
    let inputs = formula
        .inputs
        .iter()
        .map(cell_type_hash)
        .collect::<Result<Vec<_>>>()?;
    hash(&(&formula.operation, inputs, &formula.literals))
}
/// Primitive and composite sets are formula inputs, rather than native numeric
/// type IDs. Their formula keys therefore survive another project's store.
fn type_cell(key: &str, named: &BTreeMap<String, CellId>) -> Result<CellId> {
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
fn type_facade(
    key: &str,
    facades: &BTreeMap<String, u64>,
    named: &BTreeMap<String, CellId>,
    label: Option<&str>,
    names: &Value,
) -> Result<u64> {
    let node = crate::context::with_sets(|e| e.node(key))?;
    let metadata = &names[key];
    if node.name.is_empty() && label.is_none() && metadata["name"].is_null() {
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
    if name == node.name {
        if let Some(id) = origin {
            return Ok(id);
        }
    }
    let id = handle("cell-type-facade", &(type_cell(key, named)?, name))?;
    let mut body = if let Some(origin) = origin {
        crate::context::with(|c| c.store.read_definition(origin))?
    } else {
        let builtin = crate::context::with(|c| c.store.cell_name("@sdk", &node.name))?;
        let metadata = builtin
            .map(|binding| binding.metadata)
            .unwrap_or(Value::Null);
        json!({"kind":"Dimension","key":key,"definition":metadata["definition"],"description":metadata["description"],"owner":null,"metadata":null,"shape":null,"canonical":null,"literal_variants":null})
    };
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
    if metadata["literal_variants"].is_array() {
        body["literal_variants"] = metadata["literal_variants"].clone();
    }
    if !node.parts.is_empty() {
        body["shape"] = json!({"parts":node.parts.iter().map(|key| type_facade(key,facades,named,None,names)).collect::<Result<Vec<_>>>()?});
    }
    if node.tag == "product" {
        let mut shape = serde_json::Map::new();
        for (name, key) in [("left", &node.left), ("right", &node.right)] {
            if !key.is_empty() {
                shape.insert(
                    name.into(),
                    json!(type_facade(key, facades, named, None, names)?),
                );
            }
        }
        if !node.fields.is_empty() {
            shape.insert("fields".into(), Value::Array(node.fields.iter().map(|field| {
                Ok(json!({"name":field.name,"dtype":type_facade(&field.dtype,facades,named,None,names)?,"path":field.path}))
            }).collect::<Result<Vec<_>>>()?));
        }
        body["shape"] = Value::Object(shape);
    }
    if let Some(origin) = origin {
        body["canonical"] = json!(origin);
    }
    definition(id, body, false)?;
    Ok(id)
}
impl Graph {
    fn legacy_symbol(&mut self, proposed: &str, project: &Value) -> String {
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
    fn resolve(&self, value: &Value) -> Result<Value> {
        match value {
            Value::String(key) if key.starts_with("@typeql:") => {
                let root = key
                    .strip_suffix(":native")
                    .or_else(|| key.strip_suffix(":type"))
                    .unwrap_or(key);
                if key == root {
                    if let Some(value) = self.values.get(key) {
                        return Ok(value.clone());
                    }
                }
                if let Some(error) = self.failed.get(root) {
                    return Err(error.clone());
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
    fn project(&mut self, record: &Value) -> Result<()> {
        self.declaration_bindings.clear();
        let token = text(&record["ref"])?;
        let native = handle("store-project", &())?;
        crate::context::with(|c| {
            c.store
                .evaluate(&json!({"method":"scope","id":native,"selector":"project:model"}))
        })?;
        let facade = handle("store-project-facade", &())?;
        let project = Project {
            display_sequence: 0,
            native,
            facade,
            name: record["name"].as_str().unwrap_or("typeql").into(),
            dialect: record["dialect"].as_str().unwrap_or("snowflake").into(),
            dimensions: BTreeMap::new(),
            namespaces: BTreeMap::new(),
            namespace_order: Vec::new(),
            namespace_facades: BTreeMap::new(),
            inherited_declarations: BTreeMap::new(),
            external_models: BTreeMap::new(),
            materializations: BTreeMap::new(),
            reverse: BTreeMap::new(),
        };
        for builtin in record["builtins"].as_array().into_iter().flatten() {
            let cell = type_cell(text(&builtin["key"])?, &self.named_types)?;
            if let Some(name) = builtin["name"].as_str().filter(|s| !s.is_empty()) {
                crate::context::with(|c| {
                    c.store.cell_bind(
                        "@sdk",
                        name,
                        &CellName {
                            cell,
                            metadata: builtin.clone(),
                        },
                    )
                })?;
            }
        }
        self.values.insert(format!("{token}:native"), json!(native));
        self.values.insert(token.into(), json!(facade));
        self.projections.insert(facade, token.into());
        self.projects.insert(String::new(), project);
        self.pending_projects.insert(String::new());
        Ok(())
    }
    fn dimension(&mut self, record: &Value) -> Result<()> {
        let project = text(&record["project"])?;
        let token = text(&record["ref"])?;
        let namespace = crate::context::with(|c| {
            c.store
                .module_namespace(record["location"]["path"].as_str().unwrap_or(""))
        });
        let representation = self.resolve(&record["representation"])?;
        let view = record
            .get("view")
            .map(|value| self.resolve(value))
            .transpose()?;
        let parent = record.get("parent").map(|v| self.resolve(v)).transpose()?;
        let p = self
            .projects
            .get_mut(project)
            .ok_or("unknown declaration project")?;
        let proposed = if record["simple"] != false {
            p.display_sequence += 1;
            format!("{}_d{}", text(&record["name"])?, p.display_sequence)
        } else {
            text(&record["name"])?.into()
        };
        let name = text(&record["name"])?;
        let identity = (record["has_identity"] != false).then(|| {
            record["identity_name"]
                .as_str()
                .unwrap_or("__fact")
                .to_owned()
        });
        let representation = text(&representation)?.to_owned();
        let input = type_cell(&representation, &self.named_types)?;
        let representation_hash = crate::context::with(|c| c.store.cell_result(&input))?
            .ok_or(CoreError::Preparing)?
            .type_hash;
        let view_input = view
            .as_ref()
            .map(|value| type_cell(text(value)?, &self.named_types))
            .transpose()?;
        let parent_cell = parent
            .as_ref()
            .map(|v| -> Result<CellId> {
                let key = text(v)?;
                let cell = self
                    .named_types
                    .get(key)
                    .cloned()
                    .ok_or("dimension parent must belong to the same project")?;
                if record["has_identity"] == false
                    || storage(key)?["kind"] != storage(&representation)?["kind"]
                {
                    return Err("child and parent must use the same identity representation".into());
                }
                Ok(cell)
            })
            .transpose()?;
        let type_hash = if let Some(cell) = &view_input {
            crate::context::with(|c| c.store.cell_result(cell))?
                .ok_or(CoreError::Preparing)?
                .type_hash
        } else {
            let parent_type = parent_cell
                .as_ref()
                .map(|cell| {
                    crate::context::with(|c| {
                        c.store
                            .cell_result(cell)?
                            .map(|r| r.type_hash)
                            .ok_or(CoreError::Preparing)
                    })
                })
                .transpose()?;
            hash(&(
                "nominal",
                &namespace,
                name,
                &representation_hash,
                &parent_type,
            ))?
        };
        let cell = if let Some(cell) = view_input {
            cell
        } else {
            complete(
                CellFormula {
                    operation: "dimension".into(),
                    inputs: std::iter::once(input).chain(parent_cell).collect(),
                    literals: json!({"namespace":namespace,"source":name,"identity":identity}),
                },
                type_hash.clone(),
                json!({"nominal":name,"representation":representation_hash}),
            )?
        };
        let address = handle("cell-dimension-address", &type_hash)?;
        let key = view
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("a{address}"));
        let kind = storage(&representation)?["kind"].clone();
        let mut node = crate::sets::Node::syntax(
            key.clone(),
            if parent.is_some() {
                "refinement"
            } else {
                "atom"
            },
        );
        node.parent = parent.as_ref().and_then(Value::as_str).unwrap_or("").into();
        node.name = name.into();
        node.base_union = true;
        node.storage = kind.as_str().unwrap_or("string").into();
        if view.is_none() {
            crate::context::with_sets(|e| e.insert(node))?;
        }
        let facade = handle("cell-dimension-facade", &cell)?;
        let plan = handle("cell-dimension-plan", &cell)?;
        crate::context::with(|c| c.store.mark_definition_plan(plan))?;
        crate::context::with(|c| {
            c.store.cell_bind(
                &namespace,
                name,
                &CellName {
                    cell: cell.clone(),
                    metadata: json!({"facade":facade,"type":key,"definition":record["location"]}),
                },
            )
        })?;
        let source_name = source_symbol(&cell, &proposed)?;
        let parent_facade = parent
            .as_ref()
            .map(|v| {
                type_facade(
                    text(v)?,
                    &self.type_facades,
                    &self.named_types,
                    None,
                    &Value::Null,
                )
            })
            .transpose()?;
        let d = Dimension {
            name: name.into(),
            doc: record["doc"].clone(),
            source_name,
            key: key.clone(),
            cell: cell.clone(),
            facade,
            plan,
            row: 0,
            identity,
            alias: view.is_some(),
            parent: parent_facade,
            row_fields: record["row_fields"] == true,
            representation: type_facade(
                &representation,
                &self.type_facades,
                &self.named_types,
                None,
                &record["sets"]["names"],
            )?,
            row_type: text(&record["record_type"])?.into(),
            location: record["location"].clone(),
            fields: BTreeMap::new(),
            variants: Vec::new(),
            constraints: Vec::new(),
        };
        self.values.insert(token.into(), json!(facade));
        self.projections.insert(facade, token.into());
        self.cells.insert(facade, cell);
        self.values.insert(format!("{token}:type"), json!(key));
        self.named_types.insert(key.clone(), d.cell.clone());
        self.type_facades.insert(key.clone(), facade);
        let definition = d.cell.0.clone();
        p.dimensions.entry(definition.clone()).or_insert(d);
        self.pending_projects.insert(project.into());
        self.finish_dimension(project, &definition, text(&record["null"])?)
    }
    fn finish_dimension(&mut self, project: &str, token: &str, null: &str) -> Result<()> {
        let p = self.projects.get_mut(project).ok_or("unknown project")?;
        let d = p.dimensions.get_mut(token).ok_or("unknown dimension")?;
        let repr = d.representation;
        let mut schema = Vec::new();
        if let Some(identity) = &d.identity {
            schema.push(json!({"name":identity,"kind":storage(&d.key)?["kind"],"nullable":false,"unique":true,"type_key":d.key}));
        }
        for field in d.fields.values().filter(|f| !f.identity) {
            let result = crate::set_requests::evaluate(&scalar(&field.returns, null))?;
            let scalar = &result["value"];
            schema.push(json!({"name":field.internal,"kind":storage(text(&scalar["type"])?)?["kind"],
                "nullable":scalar["nullable"],"unique":field.unique,"type_key":field.returns,"description":field.doc,"unused":field.unused}));
        }
        let reverse = if p.reverse.contains_key(&d.plan.to_string()) {
            crate::context::with(|c| c.store.cell_name(&d.cell.0, "@reverse"))?
                .and_then(|binding| binding.metadata["plan"].as_u64())
                .map(|id| id as usize)
        } else {
            None
        };
        crate::catalog::evaluate(
            &json!({"method":"register","plans":[{"id":d.plan,"tag":"model","name":d.source_name,"identity":d.identity,"variants":d.variants,"reverse":reverse,"fact_domain":if d.identity.is_none(){Some(&d.key)}else{None},"schema":schema}]}),
        )?;
        let mut fields = BTreeMap::new();
        if let Some(name) = &d.identity {
            let identity = metric(
                p.native,
                d.plan,
                name,
                &d.key,
                null,
                "scalar",
                &BTreeMap::new(),
                &d.location,
                &Value::Null,
                true,
                false,
            )?;
            fields.insert(name.clone(), identity);
        }
        for f in d.fields.values().filter(|f| !f.identity) {
            fields.insert(f.internal.clone(), f.native);
        }
        d.row = metric(
            p.native,
            d.plan,
            &d.source_name,
            &d.row_type,
            null,
            "row",
            &fields,
            &d.location,
            &d.doc,
            false,
            false,
        )?;
        let row_facade = handle("cell-row-facade", &d.cell)?;
        definition(
            row_facade,
            json!({"kind":"Metric","native_id":d.row,"project":p.facade}),
            false,
        )?;
        let mut properties = BTreeMap::new();
        for f in d.fields.values().filter(|f| !f.identity) {
            properties.insert(f.internal.clone(),json!({"source":d.facade,"returns":f.dtype,"unique":f.unique,"unused":f.unused,"doc":f.doc}));
        }
        let catalog = if d.row_fields || d.fields.values().any(|f| f.imported) {
            std::iter::once(d.facade)
                .chain(d.fields.values().filter(|f| f.imported).map(|f| f.facade))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        definition(
            d.facade,
            json!({"kind":"Dimension","cell":d.cell.0,"key":d.key,"name":d.name,"named":true,"alias":d.alias,"definition":d.location,
            "description":d.doc,"owner":{"project":p.facade,"dtype":d.facade,"value":row_facade,"representation":repr,"declared_parent":d.parent,"catalog":catalog,"lifted_fields":{},"row_fields":d.row_fields,"declared_fields":fields.keys().map(|name|(name.clone(),true)).collect::<BTreeMap<_,_>>()},
            "metadata":{"name":d.name,"base":repr,"parent":d.parent,"properties":properties},
            "shape":null,"canonical":null,"literal_variants":null}),
            false,
        )?;
        crate::catalog::evaluate(
            &json!({"method":"source","project":p.native,"type":d.key,"source":{"plan":d.plan,"identity":d.identity}}),
        )?;
        let members = d
            .fields
            .values()
            .map(|f| f.cell.clone())
            .chain(d.constraints.iter().cloned())
            .collect::<Vec<_>>();
        let composition = CellFormula {
            operation: "composition".into(),
            inputs: members,
            literals: json!(d.fields.values().map(|f| &f.name).collect::<Vec<_>>()),
        };
        let mut member_types = crate::context::with(|c| {
            d.fields
                .values()
                .map(|f| {
                    let result = c.store.cell_result(&f.cell)?.ok_or(CoreError::Preparing)?;
                    Ok(json!({"name":f.name,"type":result.type_hash,"value":result.value}))
                })
                .collect::<Result<Vec<_>>>()
        })?;
        for constraint in &d.constraints {
            let result = crate::context::with(|c| c.store.cell_result(constraint))?
                .ok_or(CoreError::Preparing)?;
            member_types.push(json!({"constraint":result.value,"type":result.type_hash}));
        }
        let composition = complete(
            composition,
            hash(&member_types)?,
            json!({"members":member_types}),
        )?;
        crate::context::with(|c| {
            c.store.cell_bind(
                &d.cell.0,
                "*",
                &CellName {
                    cell: composition,
                    metadata: json!({}),
                },
            )
        })?;
        Ok(())
    }
    fn variants(&mut self, record: &Value) -> Result<()> {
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
    fn dimension_reference(&self, reference: &str) -> Result<String> {
        let facade = self
            .values
            .get(reference)
            .ok_or("unknown dimension reference")?;
        self.cells
            .get(&integer(facade)?)
            .map(|cell| cell.0.clone())
            .ok_or_else(|| "reference is not a dimension".into())
    }
    fn field(&mut self, record: &Value) -> Result<()> {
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
    fn append(&mut self, record: &mut Value) -> Result<()> {
        fn include_sets(record: &Value) -> Result<()> {
            if let Some(nodes) = record["sets"]
                .as_array()
                .or_else(|| record["sets"]["nodes"].as_array())
            {
                crate::context::with_sets(|e| {
                    for node in nodes {
                        e.insert(
                            serde_json::from_value(node.clone())
                                .map_err(|e| CoreError::Invalid(e.to_string()))?,
                        )?;
                    }
                    Ok(())
                })?;
            }
            if let Some(values) = record.as_object() {
                for (key, value) in values {
                    if key != "sets" {
                        include_sets(value)?;
                    }
                }
            }
            if let Some(values) = record.as_array() {
                for value in values {
                    include_sets(value)?;
                }
            }
            Ok(())
        }
        include_sets(record)?;
        if record["kind"] != "project" {
            for builtin in record["builtins"].as_array().into_iter().flatten() {
                let cell = type_cell(text(&builtin["key"])?, &self.named_types)?;
                crate::context::with(|c| {
                    c.store.cell_bind(
                        "@sdk",
                        text(&builtin["name"])?,
                        &CellName {
                            cell,
                            metadata: builtin.clone(),
                        },
                    )
                })?;
            }
        }
        fn names(graph: &Graph, value: &mut Value) -> Result<()> {
            if let Some(metadata) = value["sets"]["expression_names"].as_array().cloned() {
                for annotation in metadata {
                    let key = graph.resolve(&annotation["value"])?;
                    value["sets"]["names"][text(&key)?] = annotation["metadata"].clone();
                }
                value["sets"]
                    .as_object_mut()
                    .unwrap()
                    .remove("expression_names");
            }
            if let Some(values) = value.as_object_mut() {
                for (key, value) in values {
                    if key != "sets" {
                        names(graph, value)?;
                    }
                }
            }
            if let Some(values) = value.as_array_mut() {
                for value in values {
                    names(graph, value)?;
                }
            }
            Ok(())
        }
        names(self, record)?;
        match record["kind"].as_str().unwrap_or("") {
            "project" => self.project(record),
            "restore" => self.restore(record),
            "dimension" => self.dimension(record),
            "field" => self.field(record),
            "member" | "call" | "binary" | "unary" | "formula" | "sdk" => self.formula(record),
            "set_source" => self.set_source(record),
            "variants" => self.variants(record),
            "metric_view" | "reference_group" => self.reference_view(record),
            "project_member" => self.project_metadata(record),
            "namespace" => self.namespace(record),
            "callable" => self.callable(record),
            "namespace_metadata" => self.namespace_metadata(record),
            "export" => self.export(record),
            kind => Err(format!("unknown module declaration {kind}").into()),
        }
    }
    fn reject(&mut self, record: &Value, error: CoreError) -> Result<()> {
        if std::env::var("TYPEQL_STORAGE_TRACE").as_deref() == Ok("1") {
            eprintln!(
                "module graph rejected {} {} {} at {}:{}: {}",
                record["kind"],
                record["name"],
                record["ref"],
                record["location"]["path"],
                record["location"]["line"],
                error
            );
        }
        if let Some(reference) = record["ref"].as_str() {
            self.failed.insert(reference.into(), error.clone());
        }
        let project = record["project"]
            .as_str()
            .and_then(|id| self.projects.get(id))
            .map(|p| p.facade)
            .unwrap_or(0);
        let mut inputs = Vec::new();
        let mut scope = String::new();
        if let Some(domain) = record["domain"]
            .as_str()
            .and_then(|id| self.dimension_reference(id).ok())
            .and_then(|id| self.projects.values().find_map(|p| p.dimensions.get(&id)))
        {
            inputs.push(domain.cell.clone());
            scope = domain.cell.0.clone();
        }
        if let Ok(value) = self.resolve(&record["returns"]) {
            if let Some(key) = value.as_str() {
                inputs.push(type_cell(key, &self.named_types)?);
            }
        }
        let syntax = self
            .rejected_syntax(record, &mut inputs)
            .unwrap_or(Value::Null);
        // A rejected formula has no computed result. Diagnostics belong to
        // name metadata, so their text cannot mutate a shared formula cell.
        let cell = crate::context::with(|c| {
            c.store.cell_put(&CellFormula {
                operation: format!("invalid-{}", record["kind"].as_str().unwrap_or("node")),
                inputs,
                literals: json!({"name":record["name"],"unique":record["unique"],"identity":record["identity"],"nullable":record["nullable"],"syntax":syntax}),
            })
        })?;
        let mut diagnostic = record["location"].clone();
        diagnostic["message"] = json!(error.to_string());
        let name = format!("@error:{}:{}", cell.0, hash(&record["location"])?);
        crate::context::with(|c| {
            c.store.cell_bind(
                &scope,
                &name,
                &CellName {
                    cell: cell.clone(),
                    metadata: json!({"diagnostic":diagnostic}),
                },
            )
        })?;
        let facade = handle("cell-error-facade", &cell)?;
        definition(
            facade,
            json!({"kind":"Error","cell":cell.0,"project":project,
            "definition":record["location"],"message":error.to_string()}),
            false,
        )?;
        if let Some(reference) = record["ref"].as_str() {
            self.values.insert(reference.into(), json!(facade));
        }
        Ok(())
    }
    fn callable(&mut self, record: &Value) -> Result<()> {
        let token = text(&record["ref"])?;
        let id = crate::allocate()?;
        // Self captures resolve to this callable; code remains Lua code.
        self.values.insert(token.into(), json!(id));
        let mut body = self.resolve(&record["spec"])?;
        body["native_id"] = json!(id);
        definition(id, body, false)?;
        self.projections.insert(id, token.into());
        Ok(())
    }
    fn reference_view(&mut self, record: &Value) -> Result<()> {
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
        definition(id, body, record["kind"] == "reference_group")?;
        self.values.insert(token.into(), json!(id));
        Ok(())
    }
    fn project_metadata(&mut self, record: &Value) -> Result<()> {
        let value = self.resolve(&record["value"])?;
        let project = text(&record["project"])?;
        let p = self
            .projects
            .get_mut(project)
            .ok_or("unknown metadata project")?;
        let map = match record["slot"].as_str() {
            Some("models") => &mut p.external_models,
            Some("materializations") => &mut p.materializations,
            _ => return Err("unknown project reference slot".into()),
        };
        map.insert(format!("s:{}", text(&record["name"])?), integer(&value)?);
        self.pending_projects.insert(project.into());
        Ok(())
    }
    fn namespace(&mut self, record: &Value) -> Result<()> {
        let p = self
            .projects
            .get_mut(text(&record["project"])?)
            .ok_or("unknown namespace project")?;
        let token = text(&record["ref"])?;
        let name = text(&record["name"])?;
        let native = integer(&crate::context::with(|c| {
            c.store.evaluate(&json!({"method":"scope","parent_id":p.native,"selector":format!("namespace:{name}"),"path":record["location"]["path"]}))
        })?)?;
        crate::context::with(|c| {
            c.store.evaluate(&json!({"method":"bind","scope_id":p.native,"name":name,"target_id":native,"path":record["location"]["path"],"line":record["location"]["line"]}))
        })?;
        let facade = handle("namespace-facade", &name)?;
        self.values.insert(token.into(), json!(facade));
        self.projections.insert(facade, token.into());
        self.values.insert(format!("{token}:native"), json!(native));
        p.namespaces.insert(
            token.into(),
            Namespace {
                native,
                facade,
                name: name.into(),
                members: BTreeMap::new(),
                definitions: BTreeMap::new(),
                imports: Vec::new(),
                presentation: json!({}),
            },
        );
        p.namespace_facades.insert(format!("s:{name}"), facade);
        p.namespace_order.push(name.into());
        self.pending_projects
            .insert(text(&record["project"])?.into());
        Ok(())
    }
    fn namespace_metadata(&mut self, record: &Value) -> Result<()> {
        let project = text(&record["project"])?;
        let p = self
            .projects
            .get_mut(project)
            .ok_or("unknown namespace project")?;
        let ns = p
            .namespaces
            .get_mut(text(&record["namespace"])?)
            .ok_or("unknown namespace")?;
        if let Some(imports) = record["imports"].as_array() {
            ns.imports = imports
                .iter()
                .map(|v| text(v).map(str::to_owned))
                .collect::<Result<_>>()?;
        }
        if record["presentation"].is_object() {
            ns.presentation = record["presentation"].clone();
        }
        self.pending_projects.insert(project.into());
        Ok(())
    }
    fn export(&mut self, record: &Value) -> Result<()> {
        let target = self.resolve(&record["value"])?;
        let value = if let Some(id) = target.as_u64() {
            id
        } else {
            type_facade(
                text(&target)?,
                &self.type_facades,
                &self.named_types,
                None,
                &Value::Null,
            )?
        };
        let exported_cell = if let Some(cell) = self.cells.get(&value) {
            Some(cell.clone())
        } else if let Some(key) = target.as_str() {
            Some(type_cell(&key, &self.named_types)?)
        } else {
            None
        };
        let p = self
            .projects
            .get_mut(text(&record["project"])?)
            .ok_or("unknown export project")?;
        let ns = p
            .namespaces
            .get_mut(text(&record["namespace"])?)
            .ok_or("unknown export namespace")?;
        let name = text(&record["name"])?;
        ns.members.insert(format!("s:{name}"), value);
        crate::context::with(|c| {
            c.store.evaluate(&json!({"method":"bind","scope_id":ns.native,"name":name,"target_id":value,"path":record["location"]["path"],"line":record["location"]["line"]}))
        })?;
        ns.definitions
            .insert(name.into(), record["location"].clone());
        if let Some(cell) = exported_cell {
            crate::context::with(|c| {
                c.store.cell_bind(
                    &ns.name,
                    name,
                    &CellName {
                        cell: cell.clone(),
                        metadata: json!({"facade":value,"definition":record["location"]}),
                    },
                )
            })?;
        }
        self.pending_projects
            .insert(text(&record["project"])?.into());
        Ok(())
    }
    pub(crate) fn flush(&mut self) -> Result<()> {
        for (project, dimension, null) in std::mem::take(&mut self.pending_dimensions) {
            self.finish_dimension(&project, &dimension, &null)?;
        }
        for project in std::mem::take(&mut self.pending_projects) {
            self.projects
                .get(&project)
                .ok_or("unknown pending project")?
                .publish()?;
        }
        Ok(())
    }
}
impl Project {
    fn publish(&self) -> Result<()> {
        let spaces = self
            .namespace_order
            .iter()
            .map(|name| {
                let ns = self
                    .namespaces
                    .values()
                    .find(|ns| &ns.name == name)
                    .unwrap();
                json!({"name":ns.name,"imports":ns.imports})
            })
            .collect::<Vec<_>>();
        crate::namespaces::evaluate(&json!({"method":"imports","spaces":spaces}))?;
        for ns in self.namespaces.values() {
            let imports = ns
                .imports
                .iter()
                .map(|name| {
                    self.namespaces
                        .values()
                        .find(|ns| &ns.name == name)
                        .map(|ns| ns.native)
                        .ok_or_else(|| CoreError::Invalid(format!("unknown namespace {name}")))
                })
                .collect::<Result<Vec<_>>>()?;
            crate::context::with(|c| {
                c.store.evaluate(&json!({"method":"scope","id":ns.native,"parent_id":self.native,"selector":format!("namespace:{}",ns.name),"imports":imports}))
            })?;
        }
        for ns in self.namespaces.values() {
            let mut members = BTreeMap::new();
            for (name, fallback) in &ns.members {
                let value = crate::context::with(|c| {
                    let Some(binding) =
                        c.store.cell_name(&ns.name, name.trim_start_matches("s:"))?
                    else {
                        return Ok(*fallback);
                    };
                    if c.store.cell_result(&binding.cell)?.is_none() {
                        return Err(CoreError::Preparing);
                    }
                    integer(&binding.metadata["facade"])
                })?;
                members.insert(name.clone(), value);
            }
            definition(
                ns.facade,
                json!({"kind":"Namespace","project":self.facade,"native_id":ns.native,"name":ns.name,
                "imports":ns.imports,"members":members,"definitions":ns.definitions,"title":ns.presentation["title"],"description":ns.presentation["description"],"layer":ns.presentation["layer"]}),
                true,
            )?;
        }
        let mut declarations = self.inherited_declarations.clone();
        let mut models = BTreeMap::new();
        for d in self.dimensions.values() {
            models.insert(
                format!("s:{}", d.source_name),
                handle("cell-row-facade", &d.cell)?,
            );
            for field in d.fields.values() {
                declarations.insert(field.declaration.to_string(), field.facade);
            }
        }
        models.extend(self.external_models.clone());
        definition(
            self.facade,
            json!({"kind":"Project","native_id":self.native,"name":self.name,"dialect":self.dialect,
            "namespaces":self.namespace_facades,
            "namespace_order":self.namespace_order,"declarations":declarations,"models":models,"materializations":self.materializations,"reverse":self.reverse}),
            true,
        )
    }
}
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
            if let Some(error) = graph.failed.get(reference) {
                return Err(error.clone());
            }
        }
        Ok(())
    })
}
pub(crate) fn append(record: &Value, error: Option<CoreError>) -> Result<()> {
    let mut record = record.clone();
    if record.get("project").is_some() {
        record["project"] = json!("");
    }
    crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        let outcome = error.map_or_else(|| graph.append(&mut record), Err);
        match outcome {
            Err(error @ CoreError::Invalid(_)) => graph.reject(&record, error),
            result => result,
        }
    })
}
pub(crate) fn execute(request: &Value) -> Result<Value> {
    if request["method"] == "append" {
        for record in request["records"]
            .as_array()
            .ok_or("missing module records")?
        {
            append(record, None)?;
        }
        return Ok(json!(true));
    }
    crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        match request["method"].as_str().unwrap_or("") {
            "diagnostics" => {
                graph.flush()?;
                c.store.cell_errors(request["path"].as_str())
            }
            "resolve" => {
                graph.flush()?;
                graph.resolve(&request["value"])
            }
            "interface" => {
                graph.flush()?;
                graph.member_interface(request)
            }
            "resolve_member" => {
                graph.flush()?;
                graph.resolve_member(request)
            }
            _ => Err("unknown module graph method".into()),
        }
    })
}
pub(crate) fn single(request: Value) -> Result<Value> {
    crate::context::with(|c| c.module_graph.borrow_mut().flush())?;
    let mut request = crate::context::with(|c| c.module_graph.borrow().resolve(&request))?;
    if request["operation"] == "storage" && request["method"] == "source_symbol" {
        let proposed = text(&request["proposed"])?;
        request["proposed"] = json!(crate::context::with(|c| c
            .module_graph
            .borrow_mut()
            .legacy_symbol(proposed, &request["project"])));
    }
    // Type-only copies keep their declaration cell instead of re-entering
    // legacy publication hashing through the mutable native type projection.
    if request["operation"] == "storage"
        && matches!(
            request["method"].as_str(),
            Some("definition_put" | "definitions_put")
        )
    {
        let method = request["method"].as_str().unwrap_or("").to_owned();
        crate::context::with(|c| {
            let graph = c.module_graph.borrow();
            let attach = |packet: &mut Value| -> Result<()> {
                let body = &mut packet["definition"];
                if body["kind"] == "Dimension" && body["owner"].is_null() && body["cell"].is_null()
                {
                    let mut cell = body["key"]
                        .as_str()
                        .and_then(|key| graph.named_types.get(key))
                        .cloned();
                    if cell.is_none() {
                        if let Some(name) = body["name"].as_str() {
                            if let Some((_, _, binding)) =
                                c.store.cell_names()?.into_iter().find(|(_, key, binding)| {
                                    key == name && binding.metadata["type"] == body["key"]
                                })
                            {
                                cell = Some(binding.cell);
                            }
                        }
                    }
                    if let Some(cell) = cell {
                        body["cell"] = json!(cell.0);
                    }
                }
                Ok(())
            };
            if method == "definition_put" {
                attach(&mut request)?;
            } else if method == "definitions_put" {
                for packet in request["definitions"].as_array_mut().into_iter().flatten() {
                    attach(packet)?;
                }
            }
            Ok::<(), CoreError>(())
        })?;
    }
    let mut result = crate::execute_operation(request.clone())?;
    // Formula lowering still publishes its facade through the definition
    // adapter. Keep that reference in the executor's single project directory
    // so a later member publication cannot remove the registered formula.
    if request["operation"] == "storage" {
        let definitions = match request["method"].as_str() {
            Some("definition_put") => std::slice::from_ref(&request),
            Some("definitions_put") => request["definitions"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            _ => &[],
        };
        for entry in definitions {
            let syntax = &entry["definition"]["syntax"];
            if entry["definition"]["kind"] != "Expression" || syntax["declaration"] != true {
                continue;
            }
            if let (Some(project), Some(native), Some(facade)) = (
                syntax["project"].as_u64(),
                syntax["native_id"].as_u64(),
                entry["id"].as_u64(),
            ) {
                crate::context::with(|c| -> Result<()> {
                    let mut graph = c.module_graph.borrow_mut();
                    let key = graph.projects.iter_mut().find_map(|(key, p)| {
                        if p.facade != project
                            || p.inherited_declarations.get(&native.to_string()) == Some(&facade)
                        {
                            return None;
                        }
                        p.inherited_declarations.insert(native.to_string(), facade);
                        Some(key.clone())
                    });
                    if let Some(key) = key {
                        graph.pending_projects.insert(key);
                    }
                    Ok(())
                })?;
            }
        }
    }
    if request["operation"] == "storage" && request["method"] == "definition_get" {
        if let Some(record) = crate::context::with(|c| {
            c.module_graph
                .borrow()
                .projections
                .get(&request["id"].as_u64().unwrap_or(0))
                .cloned()
        }) {
            if let Some(declaration) = crate::context::with(|c| {
                c.module_graph
                    .borrow()
                    .projection_declarations
                    .get(&record)
                    .cloned()
            }) {
                result["syntax"]["decl_reference"] = json!(declaration);
            }
            result["_record"] = json!(record);
        }
    }
    if request["operation"] == "sets" && request["method"] == "matrix" {
        if let Some(rows) = result["value"].as_array_mut() {
            for row in rows {
                if let Some(reference) = crate::context::with(|c| {
                    c.module_graph
                        .borrow()
                        .projections
                        .get(&row["id"].as_u64().unwrap_or(0))
                        .cloned()
                }) {
                    row["_record"] = json!(reference);
                }
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejected_records_without_project_keep_the_cause_and_clear_after_repair() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        engine.request(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"not-an-operation","ref":"@typeql:bad","location":{"path":"/model.lua","line":1}},
            {"kind":"member","ref":"@typeql:dependent","receiver":"@typeql:bad","name":"x","location":{"path":"/model.lua","line":2}}
        ]})).unwrap();
        for reference in ["@typeql:bad", "@typeql:dependent"] {
            let error = engine
                .request(
                    json!({"operation":"module_graph","method":"check","references":[reference]}),
                )
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("unknown module declaration not-an-operation"),
                "{error}"
            );
        }
        // A successful callback must not inherit a preceding callback's error.
        engine
            .request(json!({"operation":"module_graph","method":"check","references":[]}))
            .unwrap();
        assert!(engine
            .request(json!({"operation":"module_graph","method":"validate"}))
            .is_err());
        engine.command("commit").unwrap();
        engine.command("begin").unwrap();
        engine.request(json!({"operation":"module_graph","method":"clear_diagnostics","path":"/model.lua"})).unwrap();
        assert_eq!(
            engine
                .request(
                    json!({"operation":"module_graph","method":"diagnostics","path":"/model.lua"})
                )
                .unwrap(),
            json!([])
        );
        engine
            .request(json!({"operation":"module_graph","method":"validate"}))
            .unwrap();
    }
    #[test]
    fn restored_identity_members_keep_their_declaration_and_formula() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        engine.request(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number","primitive":"number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}],
                "builtins":[{"key":"number","name":"Number"},{"key":"null","name":"Null"},{"key":"record","name":"Record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"IdentityRow","representation":"number","record_type":"record","null":"null"},
            {"kind":"field","ref":"@typeql:id","project":"@typeql:p","domain":"@typeql:d","name":"id","returns":"number","null":"null","inverse_alias":true,"unique":true,"lowered":true},
            {"kind":"member","ref":"@typeql:applied","receiver":"@typeql:d","name":"id"},
            {"kind":"member","ref":"@typeql:warm","receiver":"@typeql:applied","name":"id"}
        ]})).unwrap();
        let resolve = |reference: &str| {
            engine
                .request(json!({"operation":"module_graph","method":"resolve","value":reference}))
                .unwrap()
        };
        let applied = integer(&resolve("@typeql:applied")).unwrap();
        let declaration = integer(&resolve("@typeql:id")).unwrap();
        let warm = resolve("@typeql:warm");
        crate::context::enter(engine.0.clone(), || {
            let mut graph = engine.0.module_graph.borrow_mut();
            assert_eq!(
                graph.expression(&json!(applied))?.declaration,
                Some(declaration)
            );
            graph.expressions.clear();
            assert_eq!(
                graph.expression(&json!(applied))?.declaration,
                Some(declaration)
            );
            Ok::<_, CoreError>(())
        })
        .unwrap();
        engine
            .request(
                json!({"operation":"module_graph","method":"append","records":[
                    {"kind":"member","ref":"@typeql:cold","receiver":applied,"name":"id"}
                ]}),
            )
            .unwrap();
        let cold = resolve("@typeql:cold");
        assert_eq!(cold, warm);
        crate::context::enter(engine.0.clone(), || {
            assert_eq!(
                engine.0.module_graph.borrow().expression(&cold)?.dtype,
                "number"
            );
            Ok::<_, CoreError>(())
        })
        .unwrap();
    }
    #[test]
    fn cold_type_metadata_copy_uses_the_saved_declaration_cell() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        engine.request(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Row","representation":"number","record_type":"record","null":"null","location":{"path":"/virtual/cold-type.lua","line":1}}
        ]})).unwrap();
        let id = engine
            .request(json!({"operation":"module_graph","method":"resolve","value":"@typeql:d"}))
            .unwrap();
        let original = engine
            .request(json!({"operation":"storage","method":"definition_get","id":id}))
            .unwrap();
        engine.command("commit").unwrap();
        let mut reader = crate::Engine::overlay(
            engine.snapshot().unwrap(),
            std::path::Path::new("cold-type-copy"),
        )
        .unwrap();
        reader.command("begin").unwrap();
        let id = reader.request(json!({"operation":"allocate"})).unwrap();
        let mut projection = json!({
            "kind":"Dimension","key":original["key"],"name":"Row","named":true,"alias":false,"filtered":false,"owner":null,"definition":original["definition"]
        });
        reader.request(json!({"operation":"storage","method":"definition_put","id":id,"definition":projection})).unwrap();
        let copied = reader
            .request(json!({"operation":"storage","method":"definition_get","id":id}))
            .unwrap();
        assert_eq!(copied["cell"], original["cell"]);
        assert!(copied["cell"].is_string());
        let dependent = reader.request(json!({"operation":"allocate"})).unwrap();
        reader
            .request(
                json!({"operation":"storage","method":"definition_put","id":dependent,
            "definition":{"kind":"Fact","dtype":id,"value":1}}),
            )
            .unwrap();
        reader.command("commit").unwrap();
        reader.command("begin").unwrap();
        projection["metadata"] =
            json!({"name":"Row","base":original["owner"]["representation"],"properties":{}});
        projection["definition"] = Value::Null;
        reader.request(json!({"operation":"storage","method":"definition_put","id":id,"definition":projection})).unwrap();
        assert_eq!(
            reader
                .request(json!({"operation":"storage","method":"definition_get","id":dependent}))
                .unwrap()["dtype"],
            id
        );
    }
    #[test]
    fn anonymous_type_projection_is_identical_at_construction_and_read_barriers() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        engine.with(|| {
            let key=crate::context::with_sets(|sets| {
                sets.insert(crate::sets::Node::syntax("0".into(),"empty"))?;
                sets.insert(crate::sets::Node::syntax("1".into(),"any"))?;
                let mut number=crate::sets::Node::syntax("n".into(),"atom");number.name="Number".into();number.primitive="number".into();sets.insert(number)?;
                let mut null=crate::sets::Node::syntax("z".into(),"atom");null.name="Null".into();null.primitive="null".into();sets.insert(null)?;
                sets.combine("union","n","z")
            }).unwrap();
            let facades=BTreeMap::new();let named=BTreeMap::new();
            let id=type_facade(&key,&facades,&named,None,&json!({(key.clone()):{"named":false,"definition":{"path":"/virtual/first.lua","line":1}}})).unwrap();
            let before=crate::context::with(|c|c.store.read_definition(id)).unwrap();
            let dependent=handle("type-projection-reader",&()).unwrap();
            definition(dependent,json!({"kind":"Fact","dtype":id,"value":1}),false).unwrap();
            crate::context::with(|c|c.flush()).unwrap();
            assert_eq!(type_facade(&key,&facades,&named,None,&Value::Null).unwrap(),id);
            assert_eq!(crate::context::with(|c|c.store.read_definition(id)).unwrap(),before);
            crate::context::with(|c|c.store.read_definition(dependent)).unwrap();
            assert_eq!(crate::context::with(|c|c.store.stats())["marked"],0);
        });
    }
    #[test]
    fn changing_realization_does_not_invalidate_a_logical_member() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        engine.request(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Row","representation":"number","record_type":"record","null":"null","location":{"path":"/virtual/cell-model.lua","line":1}},
            {"kind":"field","ref":"@typeql:f","project":"@typeql:p","domain":"@typeql:d","name":"value","returns":"number","null":"null","location":{"path":"/virtual/cell-model.lua","line":2}}
        ]})).unwrap();
        let facade = engine
            .request(json!({"operation":"module_graph","method":"resolve","value":"@typeql:d"}))
            .unwrap();
        let member = engine
            .request(
                json!({"operation":"module_graph","method":"resolve","value":"@typeql:f:native"}),
            )
            .unwrap()
            .as_u64()
            .unwrap();
        let dimension = engine
            .request(json!({"operation":"storage","method":"definition_get","id":facade}))
            .unwrap();
        let row=engine.request(json!({"operation":"storage","method":"definition_get","id":dimension["owner"]["value"]})).unwrap();
        let row = engine
            .request(json!({"operation":"catalog","method":"metric_get","id":row["native_id"]}))
            .unwrap();
        engine
            .request(json!({"operation":"storage","method":"flush"}))
            .unwrap();
        engine.with(|| {
            crate::context::with(|c| {
                assert!(c
                    .catalog
                    .borrow()
                    .declarations
                    .get(&member)
                    .unwrap()
                    .is_some());
                c.store.stats();
            })
        });
        // A legacy reader describes the same logical plan. Its first snapshot
        // must not change a source originally created by the cell executor.
        engine.with(|| {
            crate::context::with(|c| {
                c.catalog
                    .borrow_mut()
                    .sources
                    .update(&json!([{
                        "handle":{"_runtime":9000,"_revision":1},
                        "data":{"tag":"plan","id":row["plan"],"dependency_tag":"model"}
                    }]))
                    .unwrap()
            })
        });
        engine
            .request(json!({"operation":"storage","method":"flush"}))
            .unwrap();
        engine.with(|| {
            crate::context::with(|c| {
                assert!(c
                    .catalog
                    .borrow()
                    .declarations
                    .get(&member)
                    .unwrap()
                    .is_some());
                assert_eq!(c.store.stats()["marked"], 0);
            })
        });
        engine.request(json!({"operation":"catalog","method":"register","plans":[{"id":10000,"tag":"table","name":"stored","schema":[]}]})).unwrap();
        engine.request(json!({"operation":"catalog","method":"reverse","plan":row["plan"],"reverse":10000})).unwrap();
        engine
            .request(json!({"operation":"storage","method":"flush"}))
            .unwrap();
        engine.with(|| {
            crate::context::with(|c| {
                assert!(c
                    .catalog
                    .borrow()
                    .declarations
                    .get(&member)
                    .unwrap()
                    .is_some());
                assert_eq!(c.store.stats()["marked"], 0);
            })
        });
        engine.command("commit").unwrap();
        let snapshot = engine.snapshot().unwrap();
        let reader =
            crate::Engine::overlay(snapshot, std::path::Path::new("cell-context")).unwrap();
        reader.with(|| {
            crate::context::with(|c| {
                assert!(c
                    .catalog
                    .borrow()
                    .declarations
                    .get(&member)
                    .unwrap()
                    .is_some())
            })
        });
    }
}
