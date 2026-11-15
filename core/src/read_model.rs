//! Reads of the last published revision (architecture §6.4, §7). Every request
//! first waits for the one workspace rebuild covering all saves made before it;
//! a reader then pins a redb read transaction and never runs Lua. Editor queries
//! are answered on the builder thread after that wait (one queue per workspace);
//! reports and owner reads use the same published revision in parallel.
//!
//! A position the published revision cannot resolve (an uncaptured or stale
//! scope, an unknown member) has no descriptor; the client gets an empty reply.
use crate::{storage::Store, CoreError};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone)]
pub struct PublishedModel {
    pub(crate) database: Arc<redb::Database>,
    pub(crate) explorer: Option<Arc<crate::explorer::Store>>,
    pub(crate) configuration: Option<(String, String)>,
}
impl PublishedModel {
    pub fn query(&self, request: &Value) -> Result<Value, CoreError> {
        let store = Store::reader(self)?;
        if request["kind"] == "diagnostics" {
            let mut errors = store
                .cell_errors(None)?
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut syntax_paths = HashSet::new();
            for path in store.saved_files()?.paths()? {
                let state = store.evaluate(&json!({"method":"syntax_state","path":path}))?;
                for error in state["errors"].as_array().into_iter().flatten() {
                    syntax_paths.insert(path.clone());
                    let mut error = error.clone();
                    error["path"] = json!(path);
                    errors.push(error);
                }
            }
            errors.retain(|error| {
                error["code"] != "syntax_loader"
                    || !error["path"]
                        .as_str()
                        .is_some_and(|path| syntax_paths.contains(path))
            });
            return Ok(json!(errors));
        }
        if request["kind"] == "saved_source" {
            let path = request["path"]
                .as_str()
                .ok_or("missing saved source path")?;
            return store.saved_source(path);
        }
        if request["kind"] == "query_input_counts" {
            return store.query_input_counts(request["path"].as_str().ok_or("missing query path")?);
        }
        // `typeql/inspect`: the candidates of one namespace (architecture §3.4).
        if request["kind"] == "inspect" {
            if let Some(id) = request["cell"].as_str() {
                let id = crate::storage::CellId(id.into());
                let Some(formula) = store.cell_formula(&id)? else {
                    return Ok(Value::Null);
                };
                return Ok(
                    json!({"formula":formula,"result":store.cell_result_required(&id)?,"users":store.cell_users(&id)?,"refcount":store.cell_refcount(&id)?}),
                );
            }
            let namespace = request["namespace"]
                .as_str()
                .ok_or("missing inspected namespace")?;
            let mut names = serde_json::Map::new();
            for (name, binding) in store.cell_members(namespace)? {
                let metadata = &binding.metadata;
                let location = if metadata["diagnostic"].is_object() {
                    &metadata["diagnostic"]
                } else {
                    &metadata["definition"]
                };
                let candidate = json!({"cell":binding.cell.0,"location":{"path":location["path"],"line":location["line"]},
                    "declared_by":metadata["declared_by"],"message":if namespace.starts_with("@error/"){json!(store.cell_error_message(&binding)?)}else{Value::Null}});
                names.entry(name).or_insert_with(||json!([])).as_array_mut().ok_or("invalid candidate list")?.push(candidate);
            }
            return Ok(match request["name"].as_str() {
                Some(name) => names.remove(name).unwrap_or_else(|| json!([])),
                None => Value::Object(names),
            });
        }
        if request["kind"] == "inspect_names" {
            return Ok(json!(store.cell_names()?));
        }
        if request["kind"] == "inspect_cells" {
            let mut cells = std::collections::BTreeMap::<
                String,
                std::collections::BTreeMap<String, String>,
            >::new();
            for (scope, name, binding) in store.cell_names()? {
                let location = binding.metadata["facade"]
                    .as_u64()
                    .map(|id| store.declaration_location(id))
                    .transpose()?
                    .flatten();
                let path = location
                    .as_ref()
                    .map(|l| l.path.as_str())
                    .or_else(|| binding.metadata["definition"]["path"].as_str())
                    .or_else(|| binding.metadata["path"].as_str());
                let module = path
                    .map(|path| store.module_namespace(path))
                    .unwrap_or_else(|| scope.clone());
                cells
                    .entry(module)
                    .or_default()
                    .insert(format!("{scope}::{name}"), binding.cell.0);
            }
            return Ok(json!(cells));
        }
        if request["kind"] == "module_closure" {
            return store.module_closure(request);
        }
        if request["kind"] == "module_inventory" {
            return store.module_inventory();
        }
        if request["kind"] == "module_version" {
            return store.evaluate(&json!({"method":"module_version","id":request["id"]}));
        }
        let missing = || json!({"descriptor":null,"revision":store.read_revision()});
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            store.clone(),
        )));
        if request["kind"] == "explorer" {
            let packet = match request["args"][0].as_str() {
                Some("--graph") => json!({"operation":"explorer","method":"graph"}),
                Some("--explorer") => serde_json::from_str::<Value>(
                    request["args"][1]
                        .as_str()
                        .ok_or("missing Explorer packet")?,
                )
                .map_err(|e| CoreError::Invalid(e.to_string()))?,
                _ => return Ok(Value::Null),
            };
            if !matches!(
                packet["method"].as_str(),
                Some(
                    "resource"
                        | "navigation"
                        | "graph"
                        | "select"
                        | "resolve"
                        | "drawing"
                        | "namespace_metrics"
                        | "namespace_visibility"
                        | "namespace_tree"
                        | "names"
                        | "neighborhood"
                        | "missing"
                        | "namespace_edges"
                        | "counts"
                        | "groups"
                        | "hierarchy"
                        | "merge"
                        | "fixture_view"
                )
            ) {
                return Ok(Value::Null);
            }
            let Some(snapshot) = &self.explorer else {
                return Ok(Value::Null);
            };
            *engine.0.explorer.borrow_mut() =
                crate::explorer::State::from_snapshot(snapshot.clone());
            let mut packet = packet;
            packet["operation"] = json!("explorer");
            let result = engine.request(packet)?;
            return Ok(json!({"result":result,"revision":store.read_revision()}));
        }
        // Current Name/Cell projections and their ephemeral SDK views belong
        // to this explicit reader Engine for the whole query, including saved
        // definition reads. Nothing is borrowed from a builder's context.
        // An object replaced since publication has no answer, not an error.
        match engine.with(|| read_expression(&store, &engine, request)) {
            Err(CoreError::Invalid(message))
                if message.starts_with("stale ")
                    || message.starts_with("missing SDK definition") =>
            {
                Ok(missing())
            }
            other => other,
        }
    }
}
fn read_expression(
    store: &Store,
    engine: &crate::Engine,
    request: &Value,
) -> Result<Value, CoreError> {
    let missing = || json!({"descriptor":null,"revision":store.read_revision()});
    let path = request["path"].as_str().ok_or("missing read path")?;
    let offset = request["offset"].as_u64().ok_or("missing read offset")?;
    let expression = request["expression"]
        .as_str()
        .ok_or("missing read expression")?;
    let parts: Vec<_> = expression.split('.').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || !p.chars().all(|c| c == '_' || c.is_alphanumeric()))
    {
        return Ok(missing());
    }
    use crate::storage::LexicalObject;
    let declaration = &request["declaration"];
    let mut id = if let (Some(name), Some(line)) = (declaration["name"].as_str(), declaration["range"]["start"]["line"].as_u64()) {
        // Positions identify a published export for editor presentation only;
        // they never supply DSL visibility or immutable Cell identity.
        let mut matches = std::collections::BTreeSet::new();
        for key in store.source_export_names(path)? {
          for binding in store.cell_candidates(&key.namespace, &key.name)? {
            let namespace = &key.namespace;
            let location = &binding.metadata["definition"];
            if !namespace.starts_with('@') && key.name == name
                && location["line"].as_u64() == Some(line + 1)
                && location["path"].as_str().is_some_and(|p| store.canonical_file_path(p) == store.canonical_file_path(path)) {
                matches.insert((namespace.clone(), key.name.clone(), binding.cell));
            }
          }
        }
        if matches.len() != 1 { return Ok(missing()); }
        let (namespace, name, _) = matches.into_iter().next().unwrap();
        let facade = engine.request(json!({"operation":"module_graph","method":"namespace_member","namespace":namespace,"name":name}))?;
        let Some(id) = facade.as_u64() else { return Ok(missing()); };
        id
    } else { match store.lexical_object(path, offset, parts[0])? {
        LexicalObject::Container if request["operation"] == "hover" && parts.len() == 1 => {
            let mut packet = missing();
            packet["object"] = json!({"kind":"Group"});
            return Ok(packet);
        }
        LexicalObject::SdkModule => {
            let mut packet = missing();
            if parts.len() == 1 {
                packet["object"] = json!({"kind":"Module"});
            }
            return Ok(packet);
        }
        LexicalObject::Value(Some(id)) => id,
        LexicalObject::Container
        | LexicalObject::Value(None)
        | LexicalObject::Uncaptured => return Ok(missing()),
    }};
    for part in parts[if declaration.is_object() { parts.len() } else { 1 }..].iter() {
        let object = store.read_definition(id)?;
        let Some(child) = member(&store, &object, part)? else {
            return Ok(missing());
        };
        id = child;
    }
    let object = store.read_definition(id)?;
    if object["kind"] == "Error" {
        return Err(object["message"]
            .as_str()
            .unwrap_or("invalid formula")
            .into());
    }
    let mut seen = HashSet::new();
    let mut descriptor = if request["operation"] == "hover"
        && matches!(
            object["kind"].as_str(),
            Some("Project" | "Group" | "Namespace")
        ) {
        Value::Null
    } else {
        describe(
            &store,
            &engine,
            id,
            parts.last().copied().unwrap_or(""),
            &mut seen,
        )?
    };
    let bindings=engine.request(json!({"operation":"storage","method":"lexical_get","path":path,"offset":offset,"ordinal":1}))?;
    let dtype = if object["kind"] == "Dimension" {
        object.clone()
    } else {
        object["syntax"]["dtype"]
            .as_u64()
            .map(|id| store.read_definition(id))
            .transpose()?
            .unwrap_or(Value::Null)
    };
    if let Some(key) = dtype["key"].as_str() {
        let boolean = engine.with(|| {
            crate::context::with_sets(|sets| {
                let node = sets.node(key)?;
                Ok(node.tag == "atom" && node.primitive == "boolean")
            })
        })?;
        if boolean {
            // Use the shared presentation rule before lexical aliases:
            // a Boolean without a visible alias is false | true in Lua.
            let form = engine.request(json!({"operation":"sets","method":"display_form","left":key,"bool":key,"aliases":[],"names":{}}))?;
            descriptor["type"]["name"] = form["value"]["name"].clone();
        }
        if let Some((name, definition)) = alias(&engine, &store, &bindings, key)? {
            descriptor["type"]["name"] = json!(name);
            descriptor["type"]["definition"] = definition;
        }
    }
    if let Some(key) = descriptor["domain"]["key"].as_str() {
        if let Some((name, definition)) = alias(&engine, &store, &bindings, key)? {
            descriptor["domain"]["name"] = json!(name);
            descriptor["domain"]["definition"] = definition;
        }
    }
    for metric in descriptor["metrics"].as_array_mut().into_iter().flatten() {
        metric["origin"] = json!(if metric["definition"]["path"].as_str() == Some(path) {
            "local"
        } else {
            "import"
        });
    }
    Ok(json!({"id":id,"object":object,"descriptor":descriptor,"revision":store.read_revision()}))
}
fn member(store: &Store, object: &Value, name: &str) -> Result<Option<u64>, CoreError> {
    if let Some(id) = object["members"]
        .get(format!("s:{name}"))
        .and_then(Value::as_u64)
    {
        return Ok(Some(id));
    }
    // Inherited declarations still require application to the view's source;
    // their catalog entry is not a ready value of this member.
    let catalog = object["owner"]["catalog"]
        .as_array()
        .filter(|_| object["owner"]["view"] != true || object["owner"]["row_fields"] == true);
    let mut result = None;
    for id in catalog.into_iter().flatten().filter_map(Value::as_u64) {
        let entry = store.read_definition(id)?;
        if entry["syntax"]["name"] == name {
            if result.is_some() {
                return Ok(None);
            }
            result = Some(id);
        }
    }
    if let Some(dtype) = object["syntax"]["dtype"].as_u64() {
        return member(store, &store.read_definition(dtype)?, name);
    }
    Ok(result)
}
fn describe(
    store: &Store,
    engine: &crate::Engine,
    id: u64,
    name: &str,
    seen: &mut HashSet<u64>,
) -> Result<Value, CoreError> {
    if !seen.insert(id) || seen.len() > 256 {
        return Ok(Value::Null);
    }
    let object = store.read_definition(id)?;
    let kind = object["kind"].as_str().unwrap_or("");
    let (dtype, definition, description) = match kind {
        "Dimension" => (
            object.clone(),
            object["definition"].clone(),
            object["description"].clone(),
        ),
        "Expression" => {
            let Some(dtype) = object["syntax"]["dtype"].as_u64() else {
                return Ok(Value::Null);
            };
            (
                store.read_definition(dtype)?,
                published_location(store, &object)?,
                object["syntax"]["doc"].clone(),
            )
        }
        "Function" => {
            return Ok(
                json!({"kind":"function","name":name,"parameters":object["parameters"],"variadic":object["vararg"],"definition":{"path":object["path"],"line":object["line"]},"description":object["documentation"]["description"],"fallbacks":object["fallbacks"],"documentation":object["documentation"]}),
            )
        }
        "Group" | "Namespace" => {
            let mut members = Vec::new();
            for (key, id) in object["members"].as_object().into_iter().flatten() {
                if let (Some(name), Some(id)) = (key.strip_prefix("s:"), id.as_u64()) {
                    let child = store.read_definition(id)?;
                    members
                        .push(json!({"name":name,"kind":child["kind"],"typeLabel":child["name"]}));
                }
            }
            return Ok(json!({"kind":"namespace","name":name,"members":members}));
        }
        _ => return Ok(Value::Null),
    };
    let mut metrics = Vec::new();
    for id in dtype["owner"]["catalog"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|_| dtype["owner"]["view"] != true || dtype["owner"]["row_fields"] == true)
        .filter_map(Value::as_u64)
    {
        let child = store.read_definition(id)?;
        let syntax = &child["syntax"];
        if child["kind"] != "Expression" || !syntax["name"].is_string() {
            continue;
        }
        let dtype = syntax["dtype"]
            .as_u64()
            .map(|id| store.read_definition(id))
            .transpose()?
            .unwrap_or(Value::Null);
        metrics.push(json!({"name":syntax["name"],"typeLabel":dtype["name"],"typeDefinition":dtype["definition"],"definition":syntax["definition"],"description":syntax["doc"],"applicability":"full","projection":[],"origin":"declared"}));
    }
    metrics.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let mut storage = engine
        .request(json!({"operation":"sets","method":"storage","left":dtype["key"]}))
        .map(|v| v["value"].clone())
        .unwrap_or(Value::Null);
    let metric = if kind == "Expression" {
        object["syntax"]["value"].as_u64()
    } else {
        dtype["owner"]["value"]
            .as_u64()
            .and_then(|id| store.read_definition(id).ok())
            .and_then(|m| m["native_id"].as_u64())
    };
    let mut shape = metric
        .and_then(|id| {
            engine
                .with(|| crate::context::with(|c| c.catalog.borrow().metrics.get(&id)))
                .ok()
                .flatten()
        })
        .map(|m| serde_json::to_value(m.shape).unwrap())
        .unwrap_or_else(|| {
            json!(if storage["kind"] == "record" {
                "row"
            } else {
                "scalar"
            })
        });
    if dtype["owner"]["row_fields"] == true || dtype["owner"]["group_result"] == true {
        shape = json!("row");
        storage["kind"] = json!("record");
        if let Some(groups) = storage["capabilities"].as_array_mut() {
            for group in ["typeql.record", "typeql.row_transform"] {
                if !groups.contains(&json!(group)) {
                    groups.push(json!(group));
                }
            }
        }
    }
    let interface=crate::operations::evaluate(&json!({"method":"interface","shape":shape,"kind":storage["kind"],"groups":storage["capabilities"],"dimension_kind":if kind=="Expression"{"metric"}else{"dimension"}})).unwrap_or(Value::Null);
    let mut descriptor = json!({"kind":if kind=="Expression"{"metric"}else{"dimension"},"name":name,"type":{"name":dtype["name"],"definition":dtype["definition"]},"definition":definition,"description":description,"metrics":metrics,"functions":interface["functions"],"commonFunctions":interface["common_functions"],"raw":object});
    if kind == "Expression" {
        if let Some(id) = object["syntax"]["domain"]
            .as_u64()
            .or(object["syntax"]["source"].as_u64())
        {
            let source = store.read_definition(id)?;
            let source = if source["kind"] == "Dimension" {
                source
            } else {
                source["syntax"]["dtype"]
                    .as_u64()
                    .map(|id| store.read_definition(id))
                    .transpose()?
                    .unwrap_or(Value::Null)
            };
            descriptor["domain"] = json!({"key":source["key"],"name":source["name"],"definition":source["definition"]});
        }
        descriptor["invertible"] = object["syntax"]["inverse"].clone();
        if let Some(id) = metric {
            if let Ok(native) =
                engine.request(json!({"operation":"catalog","method":"metric_get","id":id}))
            {
                if let Some(expression) =
                    native["formula"].as_u64().or(native["expression"].as_u64())
                {
                    if let Ok(formula) = engine.request(
                        json!({"operation":"explorer","method":"formula","expression":expression}),
                    ) {
                        descriptor["formula"] = formula;
                    }
                }
            }
        }
    }
    Ok(descriptor)
}

fn published_location(store: &Store, object: &Value) -> Result<Value, CoreError> {
    let mut object = object.clone();
    let mut seen = HashSet::new();
    loop {
        if object["kind"] == "Expression" {
            if let Some(id) = object["syntax"]["decl"].as_u64() {
                if !seen.insert(id) {
                    return Ok(Value::Null);
                }
                object = store.read_definition(id)?;
                continue;
            }
            return Ok(object["syntax"]["definition"].clone());
        }
        return Ok(object["definition"].clone());
    }
}

/// Resolve presentation aliases through the indexed lexical inventory. A group
/// is queried by type key, so this does not enumerate a large project graph.
fn alias(
    engine: &crate::Engine,
    store: &Store,
    bindings: &Value,
    key: &str,
) -> Result<Option<(String, Value)>, CoreError> {
    fn walk(
        engine: &crate::Engine,
        store: &Store,
        id: u64,
        name: &str,
        key: &str,
        depth: usize,
        seen: &mut HashSet<u64>,
        out: &mut Vec<(String, Value)>,
    ) -> Result<(), CoreError> {
        if depth > 3 || !seen.insert(id) {
            return Ok(());
        }
        let value = store.read_definition(id)?;
        if value["kind"] == "Dimension" {
            if value["key"].as_str() == Some(key) {
                out.push((name.into(), value["definition"].clone()));
            }
        } else if matches!(value["kind"].as_str(), Some("Group" | "Namespace")) {
            let rows=engine.request(json!({"operation":"storage","method":"definition_visible","scope":id,"types":[key]}))?;
            if let Some(rows) = rows.as_array() {
                for row in rows {
                    if let (Some(id), Some(name)) = (row["id"].as_u64(), row["name"].as_str()) {
                        let child = store.read_definition(id)?;
                        out.push((name.into(), child["definition"].clone()));
                    }
                }
            } else if let Some(members) = value["members"].as_object() {
                for (name, id) in members {
                    if let (Some(name), Some(id)) = (name.strip_prefix("s:"), id.as_u64()) {
                        walk(engine, store, id, name, key, depth + 1, seen, out)?;
                    }
                }
            }
        } else if value["kind"] == "LexicalMap" {
            for (name, entry) in value["members"].as_object().into_iter().flatten() {
                if let (Some(name), Some(id)) = (name.strip_prefix("s:"), entry["value"].as_u64()) {
                    walk(engine, store, id, name, key, depth + 1, seen, out)?;
                }
            }
        }
        seen.remove(&id);
        Ok(())
    }
    let mut out = Vec::new();
    for (name, binding) in bindings.as_object().into_iter().flatten() {
        if let Some(id) = store.binding_object(&binding["value"])? {
            walk(
                engine,
                store,
                id,
                name,
                key,
                0,
                &mut HashSet::new(),
                &mut out,
            )?;
        }
    }
    out.sort_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then(a.cmp(b)));
    Ok(out.into_iter().next())
}
