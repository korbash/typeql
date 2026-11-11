//! Runtime routing between independent stores. Addresses are transient native
//! handles; they never enter formula IDs, type hashes or persisted name keys.
use crate::{
    context::{self, CoreContext},
    CoreError,
};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
type Result<T> = std::result::Result<T, CoreError>;
const MEMORY: u64 = 1 << 60;
const SHIFT: u32 = 44;
const LIMIT: usize = (1 << 15) - 1;

#[derive(Default)]
pub(crate) struct Stores {
    children: RefCell<BTreeMap<u16, Rc<CoreContext>>>,
    symbols: RefCell<BTreeMap<String, u16>>,
    active: Cell<u16>,
}
fn address(id: u64) -> Option<u16> {
    (id >= MEMORY && id < MEMORY * 2).then(|| ((id - MEMORY) >> SHIFT) as u16)
}
pub(crate) fn temporary(id: u64) -> bool {
    address(id).is_some()
}
/// Numeric routes can be reused after a runtime is discarded. A captured
/// reference belongs to the actual database instance, not to that route.
pub(crate) fn reference_store(id: u64) -> Result<Option<String>> {
    let Some(address) = address(id) else {
        return Ok(None);
    };
    context::with(|c| {
        c.project_stores
            .children
            .borrow()
            .get(&address)
            .map(|child| child.store.database_id())
            .transpose()
    })
}
impl Stores {
    pub(crate) fn active(&self) -> u16 {
        self.active.get()
    }
    pub(crate) fn reset(&self) {
        self.children.borrow_mut().clear();
        self.symbols.borrow_mut().retain(|_, store| *store == 0);
        self.active.set(0);
    }
    pub(crate) fn reset_runtime_aliases(&self) {
        self.active.set(0);
        for child in self.children.borrow().values() {
            child.catalog.borrow_mut().sources.reset_runtime();
        }
    }
    pub(crate) fn semantic_epoch(&self) -> u64 {
        self.children
            .borrow()
            .values()
            .map(|child| child.catalog.borrow().sources.semantic_epoch)
            .sum()
    }
    fn context(&self, root: &Rc<CoreContext>, address: u16) -> Result<Rc<CoreContext>> {
        if address == 0 {
            return Ok(root.clone());
        }
        self.children
            .borrow()
            .get(&address)
            .cloned()
            .ok_or_else(|| "unknown temporary project store".into())
    }
    fn symbol(&self, name: &str) -> Option<u16> {
        let symbols = self.symbols.borrow();
        symbols.get(name).copied().or_else(|| {
            name.rsplit_once(':')
                .and_then(|(name, _)| symbols.get(name).copied())
        })
    }
    fn memory(&self, root: &Rc<CoreContext>) -> Result<u16> {
        let count = self.children.borrow().len();
        if count >= LIMIT {
            return Err(CoreError::Limit("too many temporary projects".into()));
        }
        let address = (count + 1) as u16;
        let store = crate::storage::Store::memory()?;
        store.ephemeral_ids(MEMORY | ((address as u64) << SHIFT), &root.store);
        let child = Rc::new(CoreContext::new(store));
        context::enter(child.clone(), || child.command("begin"))?;
        self.children.borrow_mut().insert(address, child);
        Ok(address)
    }
    pub(crate) fn begin(&self) -> Result<()> {
        self.active.set(0);
        for child in self.children.borrow().values() {
            child.store.reset_request();
            context::enter(child.clone(), || child.command("begin"))?;
        }
        Ok(())
    }
    pub(crate) fn finish(&self, method: &str) -> Result<()> {
        for child in self.children.borrow().values() {
            context::enter(child.clone(), || child.command(method))?;
        }
        self.active.set(0);
        Ok(())
    }
    pub(crate) fn flush(&self) -> Result<()> {
        for child in self.children.borrow().values() {
            context::enter(child.clone(), || child.flush())?;
        }
        Ok(())
    }
}
fn resolve(root: &Rc<CoreContext>, value: &Value) -> Result<Value> {
    match value {
        Value::String(name) if name.starts_with("@typeql:") => {
            let address = root
                .project_stores
                .symbol(name)
                .ok_or_else(|| CoreError::Internal(format!("unknown project reference {name}")))?;
            let target = root.project_stores.context(root, address)?;
            context::enter(target, || crate::module_graph::resolve(value))
        }
        Value::Array(values) => values
            .iter()
            .map(|v| resolve(root, v))
            .collect::<Result<Vec<_>>>()
            .map(Value::Array),
        Value::Object(values) => {
            let mut out = serde_json::Map::new();
            for (key, value) in values {
                let key = if key.starts_with("@typeql:") {
                    resolve(root, &json!(key))?.to_string()
                } else {
                    key.clone()
                };
                out.insert(key, resolve(root, value)?);
            }
            Ok(Value::Object(out))
        }
        _ => Ok(value.clone()),
    }
}
fn references(value: &Value, targets: &mut BTreeSet<u16>) {
    match value {
        Value::Array(values) => {
            for value in values {
                references(value, targets);
            }
        }
        Value::Object(values) => {
            let literal = values
                .get("tag")
                .or_else(|| values.get("kind"))
                .and_then(Value::as_str)
                .is_some_and(|tag| matches!(tag, "literal" | "Literal"));
            for (key, value) in values {
                // Literals, source text, locations and read inventories are data.
                if matches!(
                    key.as_str(),
                    "nodes"
                        | "known"
                        | "sets"
                        | "sourceCode"
                        | "location"
                        | "definition"
                        | "arguments"
                        | "scope"
                ) || key == "value" && literal
                {
                    continue;
                }
                if key == "value" && !value.is_object() {
                    continue;
                }
                references(value, targets);
            }
        }
        Value::Number(value) => {
            if let Some(address) = value.as_u64().and_then(address) {
                targets.insert(address);
            }
        }
        Value::String(value) => {
            // Native set keys embed atom/refinement handles, including inside
            // unions and products. Literal spellings are outside these runs.
            for part in value.split(|c: char| !c.is_ascii_alphanumeric()) {
                if let Some(number) = part.strip_prefix('a').or_else(|| part.strip_prefix('r')) {
                    if let Some(address) = number.parse::<u64>().ok().and_then(address) {
                        targets.insert(address);
                    }
                }
            }
        }
        _ => {}
    }
}
fn symbol_stores(root: &Rc<CoreContext>, value: &Value, targets: &mut BTreeSet<u16>) {
    match value {
        Value::String(name) => {
            if let Some(store) = root.project_stores.symbol(name) {
                targets.insert(store);
            }
        }
        Value::Array(values) => {
            for value in values {
                symbol_stores(root, value, targets);
            }
        }
        Value::Object(values) => {
            for (key, value) in values {
                if key != "scope" {
                    symbol_stores(root, value, targets);
                }
            }
        }
        _ => {}
    }
}
fn control(request: &Value) -> bool {
    request["operation"] == "storage"
        && request["method"].as_str().is_some_and(|method| {
            matches!(
                method,
                "begin"
                    | "commit"
                    | "abort"
                    | "file"
                    | "file_bytes"
                    | "runtime_source"
                    | "syntax_state"
            ) || method.starts_with("module_")
                || method.starts_with("lexical_")
                || method.starts_with("context_")
                || method.starts_with("input_group")
                || method.starts_with("constructor_")
                || matches!(method, "environment" | "observe_effect" | "reuse_allowed")
        })
}
fn intrinsic(request: &Value, targets: &BTreeSet<u16>) -> bool {
    targets.is_empty()
        && (request["operation"] == "storage"
            && request["method"] == "identity"
            && request["kind"] == "dimension-metadata")
}
pub(crate) fn dispatch(request: Value) -> Result<Value> {
    if request["operation"] == "module_graph"
        && matches!(
            request["method"].as_str(),
            Some("names_begin" | "names_finish")
        )
    {
        return crate::module_graph::execute(&request);
    }
    let root = context::current();
    // Module code is shared by independent projects. Loading an exported Lua
    // function after a temporary query must not publish it into that query's
    // disposable store. Declaration records still route by their project.
    if request["operation"] == "storage" && request["method"] == "module_get" {
        root.project_stores.active.set(0);
    }
    if request["operation"] == "module_graph"
        && request["method"] == "diagnostics"
        && request["all"] == true
    {
        root.flush()?;
        let path = request["path"].as_str();
        let mut diagnostics = root
            .store
            .cell_errors(path)?
            .as_array()
            .cloned()
            .unwrap_or_default();
        for child in root.project_stores.children.borrow().values() {
            diagnostics.extend(
                child
                    .store
                    .cell_errors(path)?
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
        }
        return Ok(json!(diagnostics));
    }
    if request["operation"] == "module_graph" && request["method"] == "validate" {
        root.flush()?;
        let mut diagnostics = root
            .store
            .cell_errors(None)?
            .as_array()
            .cloned()
            .unwrap_or_default();
        for child in root.project_stores.children.borrow().values() {
            diagnostics.extend(
                child
                    .store
                    .cell_errors(None)?
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
        }
        if !diagnostics.is_empty() {
            return Err(diagnostics
                .iter()
                .map(|d| {
                    format!(
                        "{}:{}: {}",
                        d["path"].as_str().unwrap_or("<model>"),
                        d["line"].as_u64().unwrap_or(1),
                        d["message"].as_str().unwrap_or("invalid declaration")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
                .into());
        }
        return Ok(json!(true));
    }
    if request["operation"] == "module_graph" && request["method"] == "check" {
        if let Some(references) = request["references"].as_array() {
            context::enter(root.clone(), || {
                crate::module_graph::check_references(references)
            })?;
            for child in root.project_stores.children.borrow().values() {
                context::enter(child.clone(), || {
                    crate::module_graph::check_references(references)
                })?;
            }
            return Ok(json!(true));
        }
    }
    if request["operation"] == "module_graph" && request["method"] == "clear_diagnostics" {
        let path = request["path"]
            .as_str()
            .ok_or("missing diagnostic source")?;
        root.store.cell_clear_errors(path)?;
        for child in root.project_stores.children.borrow().values() {
            child.store.cell_clear_errors(path)?;
        }
        return Ok(json!(true));
    }
    if request["operation"] == "module_graph" && request["method"] == "append" {
        let mut seeded = BTreeSet::new();
        for record in request["records"]
            .as_array()
            .ok_or("missing module records")?
        {
            let address = if record["kind"] == "project" {
                if record["model"] == true {
                    0
                } else {
                    root.project_stores.memory(&root)?
                }
            } else if let Some(project) = record["project"].as_str() {
                root.project_stores
                    .symbol(project)
                    .ok_or("unknown declaration store")?
            } else if let Some(id) = record["id"].as_u64() {
                address(id).unwrap_or(0)
            } else {
                root.project_stores.active.get()
            };
            if let Some(symbol) = record["ref"].as_str() {
                root.project_stores
                    .symbols
                    .borrow_mut()
                    .insert(symbol.into(), address);
            }
            let target = root.project_stores.context(&root, address)?;
            root.project_stores.active.set(address);
            let mut targets = BTreeSet::from([address]);
            symbol_stores(&root, record, &mut targets);
            references(record, &mut targets);
            let error = (targets.len() > 1)
                .then(|| CoreError::Invalid("value belongs to another project".into()));
            let builtin_context = if record["builtin_context"] == true && seeded.insert(address) {
                &request["builtin_context"]
            } else {
                &Value::Null
            };
            context::enter(target, || {
                crate::module_graph::append(record, error, builtin_context)
            })?;
        }
        return Ok(json!(true));
    }
    if request["operation"] == "module_graph" && request["method"] == "resolve" {
        return resolve(&root, &request["value"]);
    }
    let request = resolve(&root, &request)?;
    let mut targets = BTreeSet::new();
    if !control(&request) {
        references(&request, &mut targets);
    }
    if targets.len() > 1 {
        return Err("value belongs to another project".into());
    }
    let root_id = request["id"]
        .as_u64()
        .is_some_and(|id| id > 0 && address(id).is_none());
    let utility =
        control(&request) || intrinsic(&request, &targets) || root_id && targets.is_empty();
    let address = if utility {
        0
    } else {
        targets
            .first()
            .copied()
            .unwrap_or(root.project_stores.active.get())
    };
    let target = root.project_stores.context(&root, address)?;
    if !utility {
        root.project_stores.active.set(address);
    }
    context::enter(target, || {
        if request["operation"] == "module_graph" {
            crate::module_graph::execute(&request)
        } else {
            crate::module_graph::single(request)
        }
    })
}
