//! Concurrent reads of the last committed model. A new reader pins a redb
//! read transaction; it never queues behind the semantic writer or runs Lua.
use crate::{storage::Store, CoreError};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone)]
pub struct PublishedModel {
    pub(crate) database: Arc<redb::Database>,
    pub(crate) snapshot: Option<crate::storage::overlay::Backend>,
    pub(crate) explorer: Option<Arc<crate::explorer::Store>>,
    pub(crate) semantic_revision: u64,
    pub(crate) base_epoch: u64,
    pub(crate) live_backend: Option<crate::storage::overlay::Backend>,
    pub(crate) saved_inputs: bool,
}
impl PublishedModel {
    pub fn base_revision(&self) -> u64 {
        self.live_backend
            .as_ref()
            .or(self.snapshot.as_ref())
            .map_or(0, |b| b.base_revision())
    }
    pub fn shares_backend(&self, other: &Self) -> bool {
        match (
            self.live_backend.as_ref().or(self.snapshot.as_ref()),
            other.live_backend.as_ref().or(other.snapshot.as_ref()),
        ) {
            (Some(a), Some(b)) => a.shares(b),
            _ => false,
        }
    }
    pub fn accept_signal(&mut self) {
        self.explorer = None;
        self.saved_inputs = false;
    }
    pub fn detached(&self) -> Self {
        let mut model = self.clone();
        model.live_backend = self
            .live_backend
            .as_ref()
            .or(self.snapshot.as_ref())
            .map(|b| b.pinned());
        model.snapshot = model.live_backend.as_ref().map(|b| b.pinned());
        model
    }
    pub fn shares_saved_inputs(&self) -> bool {
        self.saved_inputs
    }
    pub fn preparing() -> Value {
        json!({"freshness":{"state":"preparing","source":"published snapshot"}})
    }
    /// Reuse a derived graph only while its semantic revision remains current.
    pub fn preserve_explorer(&mut self, previous: &Self) {
        if self.explorer.is_none()
            && self.semantic_revision == previous.semantic_revision
            && self.base_epoch == previous.base_epoch
        {
            self.explorer = previous.explorer.clone();
        }
    }
    /// Called on editor input changes, before queued recomputation. Readers
    /// subsequently inspect Current flags without comparing source digests.
    pub fn invalidate_inputs(
        &mut self,
        buffers: std::collections::HashMap<String, Option<String>>,
    ) -> Result<(), CoreError> {
        let store = Store::signal_reader(self)?;
        if store.signal_buffers(&buffers)? {
            self.saved_inputs = false;
            self.explorer = None;
        }
        Ok(())
    }
    pub fn invalidate_environment(&mut self, hashes: &Value) -> Result<(), CoreError> {
        let store = Store::signal_reader(self)?;
        if store.signal_environment(hashes)? {
            self.saved_inputs = false;
            self.explorer = None;
        }
        Ok(())
    }
    pub fn query(&self, request: &Value) -> Result<Value, CoreError> {
        match self.query_current(request) {
            Err(CoreError::Preparing) => Ok(Self::preparing()),
            result => result,
        }
    }
    fn query_current(&self, request: &Value) -> Result<Value, CoreError> {
        let store = Store::reader(self)?;
        if request["kind"] == "module_closure" {
            return store.module_closure(request);
        }
        if request["kind"] == "module_inventory" {
            return store.module_inventory();
        }
        if request["kind"] == "module_version" {
            return store.evaluate(&json!({"method":"module_version","id":request["id"]}));
        }
        let mut inputs = crate::EngineInputs::default();
        for buffer in request["buffers"].as_array().into_iter().flatten() {
            if let Some(path) = buffer["path"].as_str() {
                inputs
                    .overlays
                    .insert(path.into(), buffer["source"].as_str().map(str::to_owned));
            }
        }
        if let (Some(path), Some(source)) = (request["path"].as_str(), request["source"].as_str()) {
            inputs.overlays.insert(path.into(), Some(source.into()));
        }
        *store.explicit_inputs.borrow_mut() = Some(inputs);
        let missing = || json!({"descriptor":null,"freshness":{"state":"current","source":"published snapshot"}});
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
                return Ok(Self::preparing());
            };
            *engine.0.explorer.borrow_mut() =
                crate::explorer::State::from_snapshot(snapshot.clone());
            let base_changed = self
                .live_backend
                .as_ref()
                .is_some_and(|backend| backend.semantic_base_epoch() != self.base_epoch);
            if base_changed || self.semantic_revision != store.semantic_revision() {
                return Ok(Self::preparing());
            }
            let mut packet = packet;
            packet["operation"] = json!("explorer");
            let mut result = engine.request(packet)?;
            let freshness = json!({"state":"current","revision":store.read_revision(),"source":"published snapshot"});
            if let Some(object) = result.as_object_mut() {
                object.insert("freshness".into(), freshness.clone());
            }
            return Ok(json!({"result":result,"freshness":freshness}));
        }
        let path = request["path"].as_str().ok_or("missing read path")?;
        let offset = request["offset"].as_u64().ok_or("missing read offset")?;
        let expression = request["expression"]
            .as_str()
            .ok_or("missing read expression")?;
        let uncaptured = || {
            let mut packet = Self::preparing();
            packet["runtime_required"] = json!(true);
            packet
        };
        let parts: Vec<_> = expression.split('.').collect();
        if parts
            .iter()
            .any(|p| p.is_empty() || !p.chars().all(|c| c == '_' || c.is_alphanumeric()))
        {
            return Ok(match store.lexical_object(path, offset, "")? {
                crate::storage::LexicalObject::Uncaptured => uncaptured(),
                crate::storage::LexicalObject::Stale => Self::preparing(),
                crate::storage::LexicalObject::Value(_)
                | crate::storage::LexicalObject::SdkModule
                | crate::storage::LexicalObject::Container => missing(),
            });
        }
        let mut id = match store.lexical_object(path, offset, parts[0])? {
            crate::storage::LexicalObject::Container => {
                if request["operation"] != "hover" || parts.len() != 1 { return Ok(uncaptured()); }
                let mut packet = missing();
                packet["object"] = json!({"kind":"Group"});
                return Ok(packet);
            }
            crate::storage::LexicalObject::SdkModule => {
                let mut packet = missing();
                if parts.len() == 1 {
                    packet["object"] = json!({"kind":"Module"});
                }
                return Ok(packet);
            }
            crate::storage::LexicalObject::Value(Some(id)) => id,
            crate::storage::LexicalObject::Uncaptured => return Ok(uncaptured()),
            // A function body may not have run yet; let the runtime capture it.
            crate::storage::LexicalObject::Value(None) => return Ok(missing()),
            crate::storage::LexicalObject::Stale => return Ok(Self::preparing()),
        };
        for part in &parts[1..] {
            if store.read_stale(id)? {
                return Ok(Self::preparing());
            }
            let object = store.read_definition(id)?;
            let Some(child) = member(&store, &object, part)? else {
                return Ok(missing());
            };
            id = child;
        }
        if store.read_stale(id)? {
            return Ok(Self::preparing());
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
        Ok(
            json!({"id":id,"object":object,"descriptor":descriptor,"freshness":{"state":"current","revision":store.read_revision()}}),
        )
    }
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
