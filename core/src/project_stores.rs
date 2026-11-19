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
const LIMIT: usize = (1 << 15) - 1;

#[derive(Default)]
pub(crate) struct Stores {
    children: RefCell<BTreeMap<u16, Rc<CoreContext>>>,
    symbols: RefCell<BTreeMap<String, u16>>,
    active: Cell<u16>,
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
    pub(crate) fn reset_active(&self) {
        self.active.set(0);
    }
    fn context(&self, root: &Rc<CoreContext>, address: u16) -> Result<Rc<CoreContext>> {
        if address == 0 {
            return Ok(root.clone());
        }
        let child = self.children
            .borrow()
            .get(&address)
            .cloned()
            .ok_or("unknown temporary project store")?;
        // A disposable project keeps its own store. The executing module is a
        // request context shared across those stores, not a project to reuse.
        if let Some((module, factory)) = root.store.saved_name_context() {
            child.store.saved_name_scope(&module, factory, false)?;
        } else {
            child.store.saved_names_end();
        }
        Ok(child)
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
        store.inherit_inputs(&root.store);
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
            context::enter(target.clone(), || target.module_graph.borrow().resolve(value))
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
                || method.starts_with("constructor_")
                || matches!(method, "environment" | "observe_effect")
        })
}
use crate::lua_boundary::DimensionInput;

fn dimension_stores(stores: &Stores, reference: &DimensionInput, targets: &mut BTreeSet<u16>) {
    match reference {
        DimensionInput::Address(token) => targets.extend(stores.symbol(token)),
        DimensionInput::Set(syntax) => {
            dimension_stores(stores, &syntax.left, targets);
            if let Some(right) = &syntax.right { dimension_stores(stores, right, targets); }
            for field in &syntax.fields { dimension_stores(stores, &field.dimension, targets); }
        }
        _ => {}
    }
}

fn physical_stores(stores: &Stores, input: &crate::lua_boundary::PhysicalInput, targets: &mut BTreeSet<u16>) {
    use crate::lua_boundary::PhysicalInput;
    match input {
        PhysicalInput::Address(key) => targets.extend(stores.symbol(key)),
        PhysicalInput::Key { .. } => (),
    }
}

pub(crate) fn name_facts(root: &Rc<CoreContext>, batch: crate::lua_boundary::DeclarationBatch) -> Result<()> {
    let mut seeded = BTreeSet::new();
    for update in batch.records {
        name_fact(root, update, batch.builtin_context.as_ref(), &mut seeded)?;
    }
    Ok(())
}

fn name_fact(
    root: &Rc<CoreContext>, update: crate::lua_boundary::NameUpdate,
    seed: Option<&crate::lua_boundary::SdkSeed>, seeded: &mut BTreeSet<u16>,
) -> Result<()> {
    let address = match &update.fact {
        crate::lua_boundary::NameFact::Project(project) => {
            if project.model { 0 } else { root.project_stores.memory(root)? }
        }
        _ => match update.store {
            Some(store) => root.project_stores.symbol(&store).ok_or("unknown declaration store")?,
            None => root.project_stores.active(),
        },
    };
    let context = root.project_stores.context(root, address)?;
    root.project_stores.active.set(address);
    let mut targets = BTreeSet::from([address]);
    let reference = match &update.fact {
        crate::lua_boundary::NameFact::Project(project) => Some(&project.reference),
        crate::lua_boundary::NameFact::Dimension(declaration) => {
            dimension_stores(&root.project_stores, &declaration.representation, &mut targets);
            for input in declaration.parent.iter().chain(&declaration.view) {
                dimension_stores(&root.project_stores, input, &mut targets);
            }
            if let Some(store) = &declaration.representation_project {
                targets.extend(root.project_stores.symbol(store));
            }
            Some(&declaration.reference)
        }
        crate::lua_boundary::NameFact::Export(declaration) => {
            targets.extend(root.project_stores.symbol(&declaration.namespace));
            if let Some(value) = &declaration.value { dimension_stores(&root.project_stores, value, &mut targets); }
            Some(&declaration.reference)
        }
        crate::lua_boundary::NameFact::Namespace(declaration) => Some(&declaration.reference),
        crate::lua_boundary::NameFact::Binary(binary) => {
            use crate::lua_boundary::ArithmeticOperand;
            for operand in [&binary.left, &binary.right] {
                match operand {
                    ArithmeticOperand::Reference { reference } => dimension_stores(&root.project_stores, reference, &mut targets),
                    ArithmeticOperand::Dimension { dimension } => dimension_stores(&root.project_stores, dimension, &mut targets),
                    ArithmeticOperand::Scalar(_) => (),
                }
            }
            Some(&binary.site.reference)
        }
        crate::lua_boundary::NameFact::Unary(unary) => {
            dimension_stores(&root.project_stores, &unary.value, &mut targets);
            Some(&unary.site.reference)
        }
        crate::lua_boundary::NameFact::Member(member) => {
            dimension_stores(&root.project_stores, &member.receiver, &mut targets);
            if let Some(source) = &member.scope.source {
                physical_stores(&root.project_stores, source, &mut targets);
            }
            Some(&member.site.reference)
        }
        crate::lua_boundary::NameFact::Call(call) => {
            dimension_stores(&root.project_stores, &call.callee, &mut targets);
            for argument in &call.arguments {
                argument.inputs(&mut |input| dimension_stores(&root.project_stores, input, &mut targets));
            }
            if let Some(returns) = call.options.as_ref().and_then(|options| options.returns.as_ref()) {
                dimension_stores(&root.project_stores, returns, &mut targets);
            }
            Some(&call.site.reference)
        }
        crate::lua_boundary::NameFact::Sdk(sdk) => {
            use crate::lua_boundary::SdkOperator::*;
            let mut visit = |input: &DimensionInput| dimension_stores(&root.project_stores, input, &mut targets);
            match &sdk.operation {
                Literal { value } | Duration { value } => {
                    if let Some(dtype) = &value.dtype { visit(dtype); }
                }
                OneOf { alternatives } => alternatives.iter().for_each(visit),
                Pair { values, .. } | Tuple { values, .. } => {
                    for component in values { component.value.inputs(&mut visit); }
                }
                CubePopulation { by } => by.inputs(&mut visit),
                CubeAxis { value, .. } | CubeLevel { value } | Defined { value } | Fact { value } | Witness { value } => visit(value),
                BindingSource { domain, .. } | BindingCatalog { domain, .. } => {
                    visit(domain);
                    if let Some(source) = &sdk.scope.source { physical_stores(&root.project_stores, source, &mut targets); }
                }
                BindingRead { source } => physical_stores(&root.project_stores, source, &mut targets),
                BindingFrom { target, target_scope, decoded, decoded_scope, sources, .. } => {
                    visit(target);
                    visit(decoded);
                    for source in target_scope.source.iter().chain(&decoded_scope.source).chain(sources.iter().map(|source| &source.value)) {
                        physical_stores(&root.project_stores, source, &mut targets);
                    }
                }
            }
            Some(&sdk.site.reference)
        }
        crate::lua_boundary::NameFact::Field(field) => {
            dimension_stores(&root.project_stores, &field.declaration.domain, &mut targets);
            dimension_stores(&root.project_stores, &field.returns, &mut targets);
            if let Some(store) = &field.returns_project { targets.extend(root.project_stores.symbol(store)); }
            Some(&field.declaration.reference)
        }
        crate::lua_boundary::NameFact::Formula(formula) => {
            dimension_stores(&root.project_stores, &formula.declaration.domain, &mut targets);
            dimension_stores(&root.project_stores, &formula.formula.reference, &mut targets);
            if let Some(value) = &formula.returns { dimension_stores(&root.project_stores, value, &mut targets); }
            Some(&formula.declaration.reference)
        }
        _ => None,
    };
    if let Some(reference) = reference {
        root.project_stores.symbols.borrow_mut().insert(reference.clone(), address);
    }
    context::enter(context.clone(), || {
        let mut graph = context.module_graph.borrow_mut();
        if let Some(seed) = seed.filter(|_| update.seed_sdk && seeded.insert(address)) { graph.seed_sdk(seed)?; }
        graph.name_fact(update.fact, targets.len() > 1)
    })
}

pub(crate) fn query_target(root: &Rc<CoreContext>, value: Option<&DimensionInput>) -> Result<u16> {
    let mut targets = BTreeSet::new();
    if let Some(value) = value { dimension_stores(&root.project_stores, value, &mut targets); }
    if targets.len() > 1 { return Err("value belongs to another store".into()); }
    Ok(targets.pop_first().unwrap_or_else(|| root.project_stores.active()))
}

pub(crate) fn with_graph<T>(
    root: &Rc<CoreContext>, target: u16, query: impl FnOnce(&crate::module_graph::Graph) -> Result<T>,
) -> Result<T> {
    let context = root.project_stores.context(root, target)?;
    context::enter(context.clone(), || {
        let graph = context.module_graph.borrow();
        query(&graph)
    })
}

pub(crate) fn namespace_exports(
    root: &Rc<CoreContext>, request: crate::lua_boundary::NamespaceExports,
) -> Result<Vec<crate::lua_boundary::PublishedExport>> {
    let target = query_target(root, request.value.as_ref())?;
    with_graph(root, target, |graph| graph.namespace_exports(request))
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
    let request = resolve(&root, &request)?;
    let address = if control(&request) || request["operation"] == "allocate" {
        0
    } else {
        root.project_stores.active()
    };
    let target = root.project_stores.context(&root, address)?;
    context::enter(target, || {
        if request["operation"] == "module_graph" {
            crate::module_graph::execute(&request)
        } else {
            crate::module_graph::single(request)
        }
    })
}

#[cfg(test)]
mod script_context_tests {
    use super::*;
    #[test]
    fn script_modules_own_independent_project_errors_and_end_with_the_command() {
        for finish in ["commit", "abort"] {
            let directory=std::env::temp_dir().join(format!("typeql-script-context-{}-{:?}",std::process::id(),std::time::SystemTime::now()));
            std::fs::create_dir_all(&directory).unwrap();
            let script=directory.join("script.lua");std::fs::write(&script,"return true").unwrap();
            let mut engine=crate::Engine::memory().unwrap();
            engine.configure(crate::EngineInputs{root:directory.clone(),engine_hash:crate::ENGINE_HASH.into(),..Default::default()}).unwrap();
            engine.command("begin").unwrap();
            engine.script_module_begin(script.to_str().unwrap()).unwrap();
            let root=engine.0.clone();
            let first=root.project_stores.memory(&root).unwrap();
            let second=root.project_stores.memory(&root).unwrap();
            assert_ne!(first,second);
            let first=root.project_stores.context(&root,first).unwrap();
            let second=root.project_stores.context(&root,second).unwrap();
            assert!(!Rc::ptr_eq(&first,&second));
            for child in [&first,&second] {
                assert_eq!(child.store.saved_name_context(),Some(("script".into(),false)));
                let cell=child.store.cell_put(&crate::storage::CellFormula{operation:"error".into(),inputs:vec![],literals:json!("cause")}).unwrap();
                child.store.cell_complete(&cell,&crate::semantic_plan::values::Completed::new(crate::semantic_plan::values::Value::Error("cause".into()),crate::semantic_plan::values::StaticType::Error).unwrap()).unwrap();
                child.store.cell_bind_error("failure",crate::storage::CellName{source:None,cell,metadata:json!({"diagnostic":{"path":"different-source.lua","line":4}})}).unwrap();
                assert_eq!(child.store.cell_members("@error/script").unwrap().len(),1);
                assert!(child.store.cell_members("@error/different-source.lua").unwrap().is_empty());
            }
            engine.command(finish).unwrap();
            assert!(engine.0.store.saved_name_context().is_none());
            assert!(first.store.saved_name_context().is_none());
            assert!(second.store.saved_name_context().is_none());
            engine.command("begin").unwrap();
            assert!(engine.0.store.saved_name_context().is_none(),"a plain command must not inherit the script owner");
            let unowned=engine.request(json!({"operation":"module_graph","method":"module_failure","path":"unowned.lua","message":"unowned failure"})).unwrap_err();
            assert!(matches!(unowned,CoreError::Internal(_)),"{unowned}");
            assert_eq!(engine.command("commit").unwrap_err(),unowned,"an Internal failure must remain sticky until rollback");
            engine.command("abort").unwrap();
            std::fs::remove_dir_all(directory).unwrap();
        }
    }
}
