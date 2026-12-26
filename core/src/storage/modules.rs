//! Execution records keyed by module name. Semantic exports remain live Names.
use super::cells::User;
use super::*;
mod plan;
use crate::interrupt::{count_work, WorkKind};
use crate::lua_boundary::{
    CallableCode, CallableKey, DeferredCall, DimensionInput, LogicalShape, ModuleInfo, ModuleOutput, ModuleSave,
    OutputKey, OutputTables,
};
use crate::CoreError;
pub(super) use plan::Wave;
use std::collections::{BTreeMap, BTreeSet};
pub(super) const MODULES: TableDefinition<&str, &[u8]> = TableDefinition::new("modules");

#[derive(Default, PartialEq, Serialize, Deserialize)]
pub(super) struct ModuleRecord {
    pub name: String,
    pub path: String,
    pub code: String,
    pub source_hash: Option<String>,
    pub executed: bool,
    pub output: Option<ModuleOutput>,
    pub callables: BTreeMap<String, CallableCode>,
    pub conservative: Vec<String>,
    pub exports: Vec<CellNameKey>,
    pub(super) inputs: CodeInputs,
    // The modules whose functions this execution ran without leaving a memo.
    // The same execution in another Lua process needs their closures.
    pub(super) closures: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CodeInputs {
    callables: BTreeMap<String, Option<String>>,
    calls: BTreeMap<(String, String), Option<CallableKey>>,
}

impl CodeInputs {
    pub(super) fn current(&self, db: &Store) -> Result<Self> {
        Ok(Self {
            calls: self
                .calls
                .keys()
                .map(|(ns, name)| {
                    let key = db.callable_selected(ns, name)?;
                    Ok(((ns.clone(), name.clone()), key))
                })
                .collect::<Result<_>>()?,
            callables: self
                .callables
                .keys()
                .map(|name| Ok((name.clone(), db.callable_version(name)?)))
                .collect::<Result<_>>()?,
        })
    }

    pub(super) fn record_in_caller(&self, db: &Store) -> Result<()> {
        for ((ns, name), key) in &self.calls {
            db.observe_namespace_call(ns, name, key.clone())?;
        }
        for (name, version) in &self.callables {
            db.record_callable_version(name, version.clone());
        }
        Ok(())
    }
}

/// Only the returned dimension and its diagnostic source are needed by a reader.
/// The mutable name in `input` is resolved against that same published revision.
pub(crate) struct ReturnedView {
    pub(crate) module: String,
    pub(crate) path: String,
    pub(crate) input: CellInput,
    pub(crate) view: Option<crate::scope::Import>,
    source: Option<String>,
}

impl ReturnedView {
    pub(crate) fn location(&self) -> DeclarationLocation {
        let line = self
            .source
            .as_deref()
            .and_then(typeql_protocol::lua::returned_view_line)
            .unwrap_or(1) as u64;
        DeclarationLocation {
            path: self.path.clone(),
            line,
        }
    }
}

impl ModuleRecord {
    fn decode(bytes: &[u8]) -> Result<Self> {
        count_work(WorkKind::ModuleDecodes);
        decode(bytes)
    }

    pub(super) fn returned_view(self, source: Option<String>) -> Option<ReturnedView> {
        let ModuleOutput::Symbolic {
            input,
            shape: LogicalShape::Dimension,
            view,
            ..
        } = self.output?
        else {
            return None;
        };
        Some(ReturnedView {
            module: self.name,
            path: self.path,
            input,
            view,
            source,
        })
    }
}

/// An executable saved source and the ordinary dependencies it observed.
#[derive(Clone, Debug)]
pub struct ModulePath {
    pub name: String,
    pub path: String,
}

#[derive(Debug)]
pub enum ModuleStep {
    Execute(ModulePath),
    Remove(ModulePath),
    UnresolvedCall { module: ModulePath, call: DeferredCall },
    Complete,
}

pub struct ModulePlan(());

impl ModulePlan {
    pub(crate) fn new(db: &Store, candidates: Vec<ModulePath>) -> Result<Self> {
        db.writer()?
            .module_wave
            .replace(Some(Wave::prepare(db, candidates)?));
        Ok(Self(()))
    }

    pub(crate) fn next(&mut self, db: &Store) -> Result<ModuleStep> {
        let Some(mut wave) = db.writer()?.module_wave.borrow_mut().take() else {
            return Ok(ModuleStep::Complete);
        };
        wave.refresh_publications(db)?;
        let step = wave.next();
        let step = match step {
            Some(ModuleStep::Execute(module))
                if db
                    .source_record(&module.path)?
                    .is_none_or(|file| file.active_hash.is_none()) =>
            {
                Some(ModuleStep::Remove(module))
            }
            step => step,
        };
        if let Some(step) = step {
            db.writer()?.module_wave.replace(Some(wave));
            Ok(step)
        } else {
            Ok(ModuleStep::Complete)
        }
    }
}

struct ModuleCapture {
    name: String,
    roots: Vec<(CellNameKey, CellId, Option<DeclarationLocation>)>,
}

impl ModuleCapture {
    fn root(
        &mut self,
        input: CellInput,
        path: &[OutputKey],
        construction: Option<DeclarationLocation>,
    ) -> Result<CellInput> {
        let CellInput::Cell(cell) = input else {
            return Ok(input);
        };
        let name = if path.is_empty() {
            self.name.clone()
        } else {
            format!("{}:{:x}", self.name, Sha256::digest(crate::canonical::key(path)?))
        };
        let key = CellNameKey::Project(ProjectName::ModuleReturn(name));
        self.roots.push((key.clone(), cell, construction));
        Ok(CellInput::Name(key))
    }
}

fn syntax_cause(module: &str, message: &str) -> String {
    format!("{message} in module {module}")
}

impl Store {
    pub(super) fn record_callable_version(&self, module: &str, hash: Option<String>) {
        let Some(wave) = self.rebuilding() else {
            return;
        };
        if let Some((owner, _)) = self.saved_name_context() {
            wave.module_inputs
                .borrow_mut()
                .entry(owner)
                .or_default()
                .callables.insert(module.into(), hash.clone());
        }
        for frame in wave.call_frames.borrow_mut().iter_mut() {
            frame.inputs.callables.insert(module.into(), hash.clone());
        }
    }

    pub(super) fn callable_version(&self, name: &str) -> Result<Option<String>> {
        Ok(self.module_definition(name)?.map(|module| module.code))
    }

    pub(crate) fn observe_namespace_call(
        &self,
        namespace: &str,
        name: &str,
        key: Option<CallableKey>,
    ) -> Result<()> {
        let address = (namespace.to_owned(), name.to_owned());
        for frame in self.writer()?.call_frames.borrow_mut().iter_mut() {
            frame.inputs.calls.insert(address.clone(), key.clone());
        }
        if let Some((caller, _)) = self.saved_name_context() {
            self.writer()?
                .module_inputs
                .borrow_mut()
                .entry(caller.clone())
                .or_default()
                .calls
                .insert(address, key.clone());
            if let Some(key) = key.filter(|key| !key.module.is_empty() && key.module != caller) {
                let version = self.callable_version(&key.module)?;
                self.record_callable_version(&key.module, version);
            }
        }
        Ok(())
    }

    pub(super) fn callable_selected(
        &self,
        namespace: &str,
        name: &str,
    ) -> Result<Option<CallableKey>> {
        Ok(self
            .read_namespace_callable(namespace.into(), name.into())?
            .map(|f| f.key))
    }

    pub(crate) fn defer_module(
        &self,
        module: ModulePath,
        call: DeferredCall,
    ) -> Result<()> {
        self.saved_name_failure(&module.name, false)?;
        self.clear_module_diagnostics(&module.name)?;
        let mut active = self.writer()?.module_wave.borrow_mut().take();
        if let Some(wave) = active.as_mut() {
            wave.defer(self, module, call)?;
        }
        self.writer()?.module_wave.replace(active);
        Ok(())
    }

    /// What the execution of the module observed: its inputs and the modules
    /// whose closures it ran.
    fn take_module_inputs(&self, name: &str) -> (CodeInputs, BTreeSet<String>) {
        let Some(wave) = self.rebuilding() else {
            return Default::default();
        };
        (
            wave.module_inputs
                .borrow_mut()
                .remove(name)
                .unwrap_or_default(),
            wave.module_closures
                .borrow_mut()
                .remove(name)
                .unwrap_or_default(),
        )
    }

    fn save_executed_module(&self, mut row: ModuleRecord) -> Result<()> {
        row.source_hash = self
            .source_record(&row.path)?
            .and_then(|file| file.semantic_hash);
        row.code = format!(
            "{:x}",
            Sha256::digest(crate::canonical::key(&(
                &row.source_hash,
                &row.inputs.calls,
                &row.inputs.callables
            ))?)
        );
        row.executed = true;
        self.save_module(&row)?;
        self.cell_sync_draft_roots()?;
        self.finish_module_wave(&row.name)
    }

    pub(super) fn finish_module_wave(&self, name: &str) -> Result<()> {
        if let Some(wave) = self.writer()?.module_wave.borrow_mut().as_mut() {
            wave.published(name);
        }
        Ok(())
    }

    fn module_attempt_errors(&self, name: &str) -> Result<Vec<(CellNameKey, CellName)>> {
        Ok(self
            .cell_diagnostic_names(Some(name))?
            .into_iter()
            .filter(|(_, candidate)| {
                candidate.metadata.diagnostic().is_some_and(|site| {
                    matches!(
                        site.code,
                        Some(
                            DiagnosticCode::ModuleFailure
                                | DiagnosticCode::LuaSyntax
                                | DiagnosticCode::LuaSyntaxDependency
                        )
                    )
                })
            })
            .collect())
    }

    /// The cause of the module's failed execution, without its position.
    pub(crate) fn module_failure_cause(&self, name: &str) -> Result<Option<String>> {
        let Some((_, candidate)) = self.module_attempt_errors(name)?.into_iter().next() else {
            return Ok(None);
        };
        let site = candidate.metadata.diagnostic().unwrap();
        if site.code == Some(DiagnosticCode::LuaSyntax) {
            if let Some(error) = self
                .source_record(&site.location.path)?
                .and_then(|file| file.syntax.into_iter().next())
            {
                return Ok(Some(syntax_cause(name, &error.message)));
            }
        }
        self.cell_error_message(&candidate).map(Some)
    }

    pub(crate) fn clear_module_diagnostics(&self, name: &str) -> Result<()> {
        for (key, _) in self.cell_diagnostic_names(Some(name))? {
            self.cell_delete_name(&key)?;
        }
        Ok(())
    }

    pub(crate) fn record_failed_execution(
        &self,
        name: &str,
        path: &str,
        unavailable: Option<(String, String)>,
    ) -> Result<()> {
        if self.source_record(path)?.is_none() {
            return Ok(());
        }
        let mut row = self.module_definition(name)?.unwrap_or_default();
        self.saved_name_failure(name, false)?;
        row.name = name.into();
        row.path = path.into();
        row.output = None;
        row.callables.clear();
        (row.inputs, row.closures) = self.take_module_inputs(name);
        if let Some(address) = unavailable {
            // A wait can originate from a cached callable whose body could
            // not be restored. Subscribe to the unavailable address, even
            // when the attempt last read a concrete key there.
            if let Some(Some(previous)) = row.inputs.calls.insert(address, None) {
                if !row.inputs.calls.values().flatten().any(|key| key.module == previous.module) {
                    row.inputs.callables.remove(&previous.module);
                }
            }
        }
        self.save_executed_module(row)
    }

    pub(crate) fn module_unavailable(&self, path: &str) -> Result<bool> {
        let module = self.module_namespace(path);
        for (_, candidate) in self.cell_diagnostic_names(Some(&module))? {
            let Some(diagnostic) = candidate.metadata.diagnostic() else {
                continue;
            };
            if diagnostic.location.path != path {
                continue;
            }
            match diagnostic.code {
                Some(DiagnosticCode::LuaSyntax | DiagnosticCode::LuaSyntaxDependency) => {
                    return Ok(true)
                }
                Some(DiagnosticCode::ModuleFailure) => {
                    return Err(self.cell_error_message(&candidate)?.into())
                }
                Some(DiagnosticCode::SqlPlannerDefect) | None => {}
            }
        }
        Ok(false)
    }

    pub(crate) fn module_get(&self, name: &str, path: &str) -> Result<ModuleInfo> {
        self.file(path)?;
        let mut file = self.source_record(path)?.ok_or("missing module source")?;
        if let Some(error) = file.syntax.first() {
            return Ok(ModuleInfo {
                error: Some(syntax_cause(name, &error.message)),
                ..Default::default()
            });
        }
        let mut policy = self.code_policy(&mut file)?;
        policy.conservative = policy
            .module_conservative
            .take()
            .unwrap_or(policy.conservative);
        let saved = self.module_definition(name)?;
        if let Some(row) = saved.as_ref().filter(|row| {
            !self.is_saved_rebuild() && row.path == path && row.source_hash == file.semantic_hash
        }) {
            if row.inputs == row.inputs.current(self)? {
                return Ok(ModuleInfo {
                    output: row.output.clone(),
                    policy: Some(policy),
                    ..Default::default()
                });
            }
        }
        if self.rebuilding().is_some() && saved.is_none() {
            self.save_module(&ModuleRecord {
                name: name.into(),
                path: path.into(),
                conservative: policy.conservative.clone(),
                ..Default::default()
            })?;
        }
        self.take_module_inputs(name);
        Ok(ModuleInfo {
            policy: Some(policy),
            ..Default::default()
        })
    }

    /// Replace a failed module's executable result and names in the saved writer.
    /// Existing Name users reselect the resulting error through the ordinary wave.
    pub(crate) fn record_syntax_failure(
        &self,
        name: &str,
        path: &str,
        _dependency: Option<&str>,
        _message: Option<&str>,
    ) -> Result<bool> {
        let Some(file) = self.source_record(path)? else {
            return Ok(false);
        };
        let mut row = self.module_definition(name)?.unwrap_or_default();
        if file.syntax.is_empty() {
            return Ok(false);
        }
        let diagnostics = file
            .syntax
            .iter()
            .map(|error| {
                let mut site = DiagnosticSite::from(DeclarationLocation {
                    path: path.into(),
                    line: error.line as u64,
                });
                site.range = Some(error.range.clone());
                site.code = Some(DiagnosticCode::LuaSyntax);
                (syntax_cause(name, &error.message), site)
            })
            .collect::<Vec<_>>();
        for (key, _) in self.cell_diagnostic_names(Some(name))? {
            self.cell_delete_name(&key)?;
        }
        for (message, diagnostic) in diagnostics {
            let cell = self.syntax_error_cell(&message)?;
            self.cell_publish_error_at(
                &cell,
                diagnostic,
                Some(NameOwner::from_module(name)),
                "",
                "syntax",
            )?;
        }
        self.saved_name_failure(name, false)?;
        row.name = name.into();
        row.path = path.into();
        row.output = None;
        row.callables.clear();
        (row.inputs, row.closures) = self.take_module_inputs(name);
        self.save_executed_module(row)?;
        Ok(true)
    }

    fn syntax_error_cell(&self, cause: &str) -> Result<CellId> {
        use crate::semantic_plan::values::{Completed, StaticType, Value as CellValue};
        self.save_cell(
            CellFormula {
                operation: crate::storage::cell_operation::Operation::Error(cause.into()),
                inputs: vec![],
            },
            Completed::new(CellValue::Error(cause.into()), StaticType::Error)?,
        )
    }

    /// A closure is an output of its defining module. Root just the symbolic
    /// leaves that escaped, under the same ownership as other module outputs.
    /// Return slots cannot collide with user table fields (strings/numbers).
    /// These private keys never become inputs of semantic formulas.
    pub(crate) fn capture_references(
        &self,
        offset: usize,
        references: Vec<DimensionInput>,
        mut logical: impl FnMut(DimensionInput) -> Result<(CellId, Option<CellNameKey>)>,
    ) -> Result<Vec<DimensionInput>> {
        let Some((name, false)) = self.saved_name_context() else {
            return Err("Lua captures require an executing module".into());
        };
        self.module_definition(&name)?.ok_or("missing capture owner")?;
        let mut capture = ModuleCapture {
            name,
            roots: Vec::new(),
        };
        let mut results = Vec::with_capacity(references.len());
        for (index, reference) in references.into_iter().enumerate() {
            // Even a published metric can move to a new domain when an alias
            // changes. Its private root follows the cell through the same wave.
            let (cell, published) = logical(reference)?;
            let index = offset.checked_add(index).ok_or("too many captures")?;
            let CellInput::Name(key) =
                capture.root(CellInput::Cell(cell), &[OutputKey::Return(index)], None)?
            else {
                unreachable!("module outputs have names");
            };
            results.push(DimensionInput::Capture { key, published });
        }
        self.publish_module_roots(capture, NameProvenance::ClosureCapture)?;
        Ok(results)
    }

    pub(crate) fn save_module_return(
        &self,
        result: ModuleSave,
        mut logical: impl FnMut(DimensionInput) -> Result<CellInput>,
    ) -> Result<ModuleOutput> {
        let mut capture = ModuleCapture {
            name: result.name.clone(),
            roots: Vec::new(),
        };
        let output = OutputTables::default().capture(
            result.output,
            &mut Vec::new(),
            &mut |input, path, construction| capture.root(logical(input)?, path, construction),
            None,
        )?;
        self.publish_module_roots(
            capture,
            NameProvenance::ModuleReturn(DeclarationLocation {
                path: result.path.clone(),
                line: 1,
            }),
        )?;
        let mut callables = result.callables;
        for callable in callables.values_mut() {
            self.position_callable(callable, true)?;
        }
        let (inputs, closures) = self.take_module_inputs(&result.name);
        self.save_executed_module(ModuleRecord {
            exports: self.cell_module_exports(&result.name)?,
            inputs,
            closures,
            name: result.name.clone(),
            path: result.path,
            output: Some(output.clone()),
            callables: callables
                .into_iter()
                .chain(
                    self.module_definition(&result.name)?
                        .into_iter()
                        .flat_map(|row| {
                            row.callables
                                .into_iter()
                                .filter(|(key, _)| key.starts_with("namespace:"))
                        }),
                )
                .collect(),
            conservative: result.conservative,
            ..Default::default()
        })?;
        Ok(output)
    }

    fn publish_module_roots(
        &self,
        capture: ModuleCapture,
        provenance: NameProvenance,
    ) -> Result<()> {
        for (key, cell, construction) in capture.roots {
            self.cell_put_name(
                &key,
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        NameOwner::from_module(capture.name.clone()),
                        provenance.clone(),
                    )
                    .with_construction(construction),
                },
            )?;
        }
        Ok(())
    }

    pub(crate) fn define_namespace_callable(
        &self,
        key: &CallableKey,
        code: Option<CallableCode>,
    ) -> Result<()> {
        if key.module.is_empty() {
            return Ok(());
        } // Unsaved command-local Lua function.
        let Some(mut code) = code else {
            if self.module_callable(key)?.is_none() {
                return Err("unknown exported Lua function".into());
            }
            return Ok(());
        };
        let mut module = self
            .module_definition(&key.module)?
            .ok_or("missing callable module")?;
        self.position_callable(&mut code, true)?;
        module.callables.insert(key.selector.clone(), code);
        self.save_module(&module)
    }

    pub(super) fn clear_namespace_callables(&self, name: &str) -> Result<()> {
        let Some(mut module) = self.module_definition(name)? else {
            return Ok(());
        };
        if module
            .callables
            .keys()
            .any(|key| key.starts_with("namespace:"))
        {
            module
                .callables
                .retain(|key, _| !key.starts_with("namespace:"));
            self.save_module(&module)?;
        }
        Ok(())
    }

    /// Callable addresses that a request may encounter as it requires
    /// modules. Availability is checked at the ordinary Lua read.
    pub(crate) fn namespace_callables(
        &self,
    ) -> Result<Vec<crate::lua_boundary::NamespaceCallable>> {
        use crate::storage::NameNamespace;
        let mut result = Vec::new();
        for (address, binding) in self.cell_namespace_functions()? {
            let CellNameKey::Object {
                namespace: NameNamespace(namespace),
                name,
            } = address
            else {
                continue;
            };
            if let Some(callable) = self.namespace_callable(namespace, name, binding)? {
                result.push(callable);
            }
        }
        Ok(result)
    }

    fn namespace_callable(
        &self,
        namespace: String,
        name: String,
        binding: CellName,
    ) -> Result<Option<crate::lua_boundary::NamespaceCallable>> {
        use crate::storage::cell_operation::Operation;
        let Some(formula) = self.formula(&binding.cell)? else {
            return Ok(None);
        };
        let Operation::CodeExport(key) = formula.operation else {
            return Ok(None);
        };
        let Some(code) = self.module_callable(&key)? else {
            return Ok(None);
        };
        Ok(Some(crate::lua_boundary::NamespaceCallable {
            namespace,
            name,
            owner: binding.metadata.owner().into(),
            key,
            code,
        }))
    }

    pub(crate) fn read_namespace_callable(
        &self,
        namespace: String,
        name: String,
    ) -> Result<Option<crate::lua_boundary::NamespaceCallable>> {
        let Some(binding) = self.cell_get_name(&CellNameKey::object(&namespace, &name))? else {
            return Ok(None);
        };
        let callable = self.namespace_callable(namespace, name, binding)?;
        Ok(callable.filter(|callable| {
            !self.rebuilding().is_some_and(|writer| {
                writer
                    .module_wave
                    .borrow()
                    .as_ref()
                    .is_some_and(|wave| wave.pending(&callable.key.module))
            })
        }))
    }

    pub(crate) fn module_callable(&self, key: &CallableKey) -> Result<Option<CallableCode>> {
        let mut code = self
            .module_definition(&key.module)?
            .and_then(|mut module| module.callables.remove(&key.selector));
        if let Some(code) = &mut code {
            self.position_callable(code, false)?;
        }
        Ok(code)
    }

    pub(super) fn module_for_file(&self, path: &str) -> Result<Option<ModuleRecord>> {
        let path = self.canonical_file_path(path);
        // Use the builder's exact key, including escaped dots and percent signs.
        // The key alone does not distinguish a path with no .lua extension.
        let name = typeql_protocol::lua::saved_module_name(&path);
        Ok(self
            .module_definition(&name)?
            .filter(|module| self.canonical_file_path(&module.path) == path))
    }

    pub(crate) fn module_return(&self, path: &str) -> Result<Option<ReturnedView>> {
        let Some(module) = self.module_for_file(path)? else {
            return Ok(None);
        };
        let Some(file) = self.source_record(&module.path)? else {
            return Ok(None);
        };
        if file.disk_hash.is_none() {
            return Ok(None);
        }
        if let Some(error) = file.syntax.first() {
            return Err(syntax_cause(&module.name, &error.message).into());
        }
        let name = module.name.clone();
        let returned = module.returned_view(file.source);
        if returned.is_none() {
            if let Some(cause) = self.module_failure_cause(&name)? {
                return Err(cause.into());
            }
        }
        Ok(returned)
    }

    pub(super) fn module_export_names(&self, name: &str) -> Result<Vec<CellNameKey>> {
        Ok(self
            .module_definition(name)?
            .map(|row| row.exports)
            .unwrap_or_default())
    }

    pub(super) fn module_save_exports(&self, name: &str, exports: Vec<CellNameKey>) -> Result<()> {
        if let Some(mut row) = self.module_definition(name)? {
            if row.exports != exports {
                row.exports = exports;
                self.save_module(&row)?;
            }
        }
        Ok(())
    }

    pub(crate) fn module_executing(&self, module: &str, path: &str) {
        let Some(wave) = self.rebuilding() else {
            return;
        };
        wave.module_files
            .borrow_mut()
            .insert(module.into(), self.canonical_file_path(path));
    }

    /// The file whose Lua code the builder executes now. A tail call leaves no
    /// frame of it to take the access file from.
    pub(crate) fn executing_file(&self) -> Option<String> {
        let (module, _) = self.saved_name_context()?;
        let files = self.rebuilding()?.module_files.borrow();
        files.get(&module).cloned()
    }

    /// A file-scope fact recorded while the builder executes a module names that
    /// module's file. Scripts have no executed module file.
    pub(crate) fn check_executing_file(&self, path: &str) -> Result<()> {
        let Some((module, false)) = self.saved_name_context() else {
            return Ok(());
        };
        let files = self.writer()?.module_files.borrow();
        let Some(file) = files.get(&module) else {
            return Ok(());
        };
        if *file == self.canonical_file_path(path) {
            return Ok(());
        }
        Err(CoreError::Invalid(format!(
            "file fact for {path} does not belong to the executing module {module}"
        )))
    }

    pub(super) fn module_definition(&self, name: &str) -> Result<Option<ModuleRecord>> {
        read!(self, tx, {
            let table = tx.open_table(MODULES).map_err(storage_error)?;
            count_work(WorkKind::ModuleLookups);
            table
                .get(name)
                .map_err(storage_error)?
                .map(|row| ModuleRecord::decode(row.value()))
                .transpose()
        })
    }

    pub(super) fn save_module(&self, module: &ModuleRecord) -> Result<()> {
        self.ensure_project()?;
        let previous = self.module_definition(&module.name)?;
        if previous.as_ref() == Some(module) {
            return Ok(());
        }
        let previous = previous.unwrap_or_default();
        self.update_call_users(&module.name, &previous.inputs, &module.inputs)?;
        let data = encode(module)?;
        self.write(|tx| {
            tx.open_table(MODULES)
                .map_err(|error| CoreError::Storage(error.to_string()))?
                .insert(module.name.as_str(), data.as_slice())
                .map_err(|error| CoreError::Storage(error.to_string()))?;
            Ok(())
        })?;
        self.project
            .borrow_mut()
            .as_mut()
            .unwrap()
            .semantic_revision += 1;
        self.row_writes.set(self.row_writes.get() + 1);
        self.row_write_bytes
            .set(self.row_write_bytes.get() + data.len() as u64);
        self.changed.set(true);
        Ok(())
    }

    fn update_call_users(
        &self,
        caller: &str,
        before: &CodeInputs,
        after: &CodeInputs,
    ) -> Result<()> {
        let edges =
            |inputs: &CodeInputs| -> BTreeSet<CellNameKey> {
                inputs
                    .calls
                    .keys()
                    .map(|(ns, name)| CellNameKey::object(ns, name))
                    .chain(inputs.callables.keys().map(|module| {
                        CellNameKey::Project(ProjectName::ModuleReturn(module.clone()))
                    }))
                    .collect()
            };
        let before = edges(before);
        let after = edges(after);
        let user = User::Module(caller.into());
        for key in before.difference(&after) {
            self.cell_transition_user(&CellInput::Name(key.clone()), &user, false)?;
        }
        for key in after.difference(&before) {
            self.cell_transition_user(&CellInput::Name(key.clone()), &user, true)?;
        }
        Ok(())
    }

    pub(crate) fn delete_module(&self, name: &str) -> Result<()> {
        let Some(previous) = self.module_definition(name)? else {
            return self.finish_module_wave(name);
        };
        self.update_call_users(name, &previous.inputs, &CodeInputs::default())?;
        self.ensure_project()?;
        self.saved_name_failure(name, false)?;
        for (key, _) in self.cell_diagnostic_names(Some(name))? {
            self.cell_delete_name(&key)?;
        }
        self.write(|tx| {
            tx.open_table(MODULES)
                .map_err(|error| CoreError::Storage(error.to_string()))?
                .remove(name)
                .map_err(|error| CoreError::Storage(error.to_string()))?;
            self.finish_module_wave(name)
        })?;
        self.project
            .borrow_mut()
            .as_mut()
            .unwrap()
            .semantic_revision += 1;
        self.changed.set(true);
        Ok(())
    }

    fn module_callable_addresses(&self, module: &str) -> Result<BTreeSet<(String, String)>> {
        use crate::storage::NameNamespace;
        let mut addresses = BTreeSet::new();
        for key in self.cell_module_exports(module)? {
            let Some(binding) = self.cell_stored_name(&key)? else {
                continue;
            };
            if !binding.metadata.is_function() {
                continue;
            }
            let key = match &key {
                CellNameKey::Project(ProjectName::Parked { key, .. }) => key.as_ref(),
                key => key,
            };
            if let CellNameKey::Object {
                namespace: NameNamespace(ns),
                name,
            } = key
            {
                addresses.insert((ns.clone(), name.clone()));
            }
        }
        Ok(addresses)
    }

    /// Stream one row at a time in module key order. Checking one view never
    /// retains the other modules' code, exports or source text.
    pub(crate) fn visit_returned_views(
        &self,
        mut visit: impl FnMut(&ReturnedView) -> Result<()>,
    ) -> Result<()> {
        read!(self, tx, {
            let table = tx.open_table(MODULES).map_err(storage_error)?;
            count_work(WorkKind::ModuleScans);
            for row in table.iter().map_err(storage_error)? {
                crate::interrupt::poll()?;
                let (_, data) = row.map_err(storage_error)?;
                let Some(mut view) = ModuleRecord::decode(data.value())?.returned_view(None) else {
                    continue;
                };
                let Some(file) = self.source_record(&view.path)? else {
                    continue;
                };
                if file.disk_hash.is_some() && file.syntax.is_empty() {
                    view.source = file.source;
                    visit(&view)?;
                }
            }
            Ok(())
        })
    }

    /// Public declaration sources are indexed by their mutable Name owner,
    /// independently of the module which invoked a constructor or any SDK facade.
    pub(crate) fn source_export_names(&self, path: &str) -> Result<Vec<CellNameKey>> {
        let owners = self
            .regions_for_file(path)?
            .into_iter()
            .map(|(owner, _)| decode::<source::RegionOwner>(&owner))
            .collect::<Result<Vec<_>>>()?;
        let mut names = std::collections::BTreeSet::new();
        for owner in owners {
            let source::RegionOwner { key, declared_by } = owner;
            if self.cell_get_name(&key)?.iter().any(|candidate| {
                candidate.metadata.owner() == declared_by
                    && candidate.metadata.definition().is_some_and(|definition| {
                        self.canonical_file_path(&definition.path) == self.canonical_file_path(path)
                    })
            }) {
                names.insert(key);
            }
        }
        Ok(names.into_iter().collect())
    }
}
