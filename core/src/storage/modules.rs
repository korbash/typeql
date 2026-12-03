//! Execution records keyed by module name. Semantic exports remain live Names.
use super::*;
mod plan;
pub(super) use plan::Wave;
#[cfg(test)]
use crate::lua_boundary::ModuleInput;
use crate::lua_boundary::{
    CallableCode, CallableKey, DimensionInput, LogicalShape, ModuleInfo, ModuleOutput, ModuleSave,
    OutputKey, OutputTables,
};
use crate::CoreError;
use std::collections::{BTreeMap, BTreeSet, HashMap};
pub(super) const MODULES: TableDefinition<&str, &[u8]> = TableDefinition::new("modules");

#[derive(Default, PartialEq, Serialize, Deserialize)]
pub(super) struct ModuleRecord {
    pub name: String,
    pub path: String,
    pub code: String,
    pub source_hash: Option<String>,
    pub output: Option<ModuleOutput>,
    pub callables: BTreeMap<String, CallableCode>,
    /// Modules the last execution required, in call order. `None` before an
    /// execution finished.
    pub required: Option<Vec<String>>,
    pub conservative: Vec<String>,
    pub exports: Vec<CellNameKey>,
    pub(super) syntax_origin: Option<String>,
    pub(super) inputs: CodeInputs,
}

#[derive(Default)]
pub(super) struct ExecutedRequires {
    ordered: Vec<String>,
    seen: HashSet<String>,
}

impl ExecutedRequires {
    fn insert(&mut self, module: &str) {
        if self.seen.insert(module.into()) {
            self.ordered.push(module.into());
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CodeInputs {
    byte_files: BTreeMap<String, Option<String>>,
    source_files: BTreeMap<String, Option<String>>,
    callables: BTreeMap<String, Option<String>>,
}

impl CodeInputs {
    pub(super) fn insert(&mut self, input: &CodeInput, hash: Option<String>) {
        match input {
            CodeInput::Bytes(path) => self.byte_files.insert(path.clone(), hash),
            CodeInput::Source(path) => self.source_files.insert(path.clone(), hash),
            CodeInput::CallableModule(name) => self.callables.insert(name.clone(), hash),
        };
    }

    pub(super) fn current(&self, db: &Store) -> Result<Self> {
        fn digests(
            files: &BTreeMap<String, Option<String>>,
            db: &Store,
            bytes: bool,
        ) -> Result<BTreeMap<String, Option<String>>> {
            files
                .keys()
                .map(|path| {
                    let file = db.source_record(path)?;
                    let hash = file.and_then(|file| {
                        if bytes {
                            file.disk_hash
                        } else {
                            file.semantic_hash
                        }
                    });
                    Ok((path.clone(), hash))
                })
                .collect()
        }
        Ok(Self {
            byte_files: digests(&self.byte_files, db, true)?,
            source_files: digests(&self.source_files, db, false)?,
            callables: self
                .callables
                .keys()
                .map(|name| Ok((name.clone(), db.callable_version(name)?)))
                .collect::<Result<_>>()?,
        })
    }

    pub(super) fn record_in_caller(&self, db: &Store) {
        for (path, hash) in &self.source_files {
            db.record_code_input(CodeInput::Source(path.clone()), hash.clone());
        }
        for (path, hash) in &self.byte_files {
            db.record_code_input(CodeInput::Bytes(path.clone()), hash.clone());
        }
        for (name, version) in &self.callables {
            db.record_code_input(CodeInput::CallableModule(name.clone()), version.clone());
        }
    }

    pub(super) fn observe(&self, db: &Store) -> Result<()> {
        if !db.read_only {
            for path in self.source_files.keys().chain(self.byte_files.keys()) {
                db.file(path)?;
            }
            for (path, expected) in &self.byte_files {
                db.command_bytes
                    .borrow_mut()
                    .entry(path.clone())
                    .or_insert_with(|| expected.clone());
            }
        }
        Ok(())
    }
}

pub(super) enum CodeInput {
    Bytes(String),
    Source(String),
    CallableModule(String),
}

#[derive(Serialize)]
pub(crate) struct ModuleInventory {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) requires: Vec<String>,
    pub(crate) conservative: Vec<String>,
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
    Blocked {
        module: ModulePath,
        dependency: String,
        message: String,
    },
    Project,
    Complete,
}

/// Cursor for the builder's execute/project steps. The Store owns the wave
/// so nested Lua requests and the cursor share the same execution graph.
pub struct ModulePlan {
    run_project: bool,
}

impl ModulePlan {
    pub(crate) fn new(db: &Store, root: Option<ModulePath>) -> Result<Self> {
        let wave = root.map(|root| Wave::prepare(db, root)).transpose()?;
        db.module_wave.replace(wave);
        Ok(Self { run_project: true })
    }

    pub(crate) fn next(&mut self, db: &Store) -> Result<ModuleStep> {
        if let Some(step) = db.module_wave.borrow_mut().as_mut().and_then(Wave::next) {
            return Ok(step);
        }
        if std::mem::take(&mut self.run_project) {
            return Ok(ModuleStep::Project);
        }
        // All execution is complete, so dormant Names can now be removed.
        let wave = db.module_wave.borrow_mut().take();
        if let Some(wave) = wave {
            let retired = wave.retired().collect::<BTreeSet<_>>();
            for name in retired {
                crate::interrupt::check()?;
                db.delete_module(name)?;
            }
        }
        Ok(ModuleStep::Complete)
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
            format!("{}:{:x}", self.name, Sha256::digest(canonical_key(path)?))
        };
        let key = CellNameKey::Project(ProjectName::ModuleReturn(name));
        self.roots.push((key.clone(), cell, construction));
        Ok(CellInput::Name(key))
    }
}

impl ModuleRecord {
    /// A module whose result is only symbolic values and namespaces: its
    /// consumers depend on its names, not on its code.
    pub(super) fn symbolic_output(&self) -> bool {
        fn symbolic(output: &ModuleOutput) -> bool {
            match output {
                ModuleOutput::Symbolic { .. }
                | ModuleOutput::Namespace(_)
                | ModuleOutput::Alias(_) => true,
                ModuleOutput::Container { entries, .. } => {
                    entries.iter().all(|(_, value)| symbolic(value))
                }
                _ => false,
            }
        }
        self.output.as_ref().is_some_and(symbolic)
    }
}

/// Dependency versions are already available when Lua finishes this module.
/// A closing require cycle is rejected before recording its edge. Symbolic
/// imports retain Names, so their cells are deliberately absent from the hash.
fn code_version(db: &Store, row: &ModuleRecord) -> Result<String> {
    crate::interrupt::count_work(crate::interrupt::WorkKind::ModuleVersions);
    let mut imports = BTreeMap::new();
    for name in row.required.iter().flatten() {
        match db.module_definition(name)? {
            Some(child) if child.symbolic_output() => {}
            child => {
                imports.insert(name, child.map(|child| child.code));
            }
        }
    }
    Ok(format!("{:x}", Sha256::digest(canonical_key(&(&row.source_hash, &row.inputs, imports))?)))
}

fn syntax_cause(module: &str, message: &str) -> String {
    format!("{message} in module {module}")
}

impl Store {
    pub(super) fn record_code_input(&self, input: CodeInput, hash: Option<String>) {
        if let Some((owner, _)) = self.saved_name_context() {
            self.module_inputs
                .borrow_mut()
                .entry(owner)
                .or_default()
                .insert(&input, hash.clone());
        }
        for frame in self.call_frames.borrow_mut().iter_mut() {
            frame.inputs.insert(&input, hash.clone());
        }
    }

    fn callable_version(&self, name: &str) -> Result<Option<String>> {
        let mut pending = BTreeSet::from([name.to_owned()]);
        let mut records = BTreeMap::new();
        while let Some(name) = pending.pop_first() {
            if records.contains_key(&name) {
                continue;
            }
            let fingerprint = self.module_definition(&name)?.map(|module| {
                pending.extend(module.inputs.callables.into_keys());
                (
                    module.code,
                    module.inputs.byte_files,
                    module.inputs.source_files,
                )
            });
            records.insert(name, fingerprint);
        }
        if records.get(name).is_none_or(Option::is_none) {
            return Ok(None);
        }
        Ok(Some(format!(
            "{:x}",
            Sha256::digest(canonical_key(&records)?)
        )))
    }

    pub(crate) fn observe_namespace_callable(&self, key: &CallableKey) -> Result<()> {
        if key.module.is_empty()
            || self
                .saved_name_context()
                .is_some_and(|(owner, _)| owner == key.module)
        {
            return Ok(());
        }
        if self.saved_rebuild.get() {
            if let Some((caller, _)) = self.saved_name_context() {
                self.link_module(&caller, &key.module, true)?;
            }
        }
        let version = self.callable_version(&key.module)?;
        self.record_code_input(CodeInput::CallableModule(key.module.clone()), version);
        Ok(())
    }

    fn take_module_inputs(&self, name: &str) -> CodeInputs {
        self.module_inputs
            .borrow_mut()
            .remove(name)
            .unwrap_or_default()
    }

    fn take_module_required(&self, name: &str) -> Vec<String> {
        self.module_required
            .borrow_mut()
            .remove(name)
            .unwrap_or_default()
            .ordered
    }

    /// A module blocked by a failed dependency stops at that `require`: it
    /// keeps the modules its previous execution required before it.
    fn blocked_module_required(&self, name: &str, dependency: &str) -> Result<Vec<String>> {
        self.take_module_required(name);
        let previous = self
            .module_definition(name)?
            .and_then(|row| row.required)
            .unwrap_or_default();
        Ok(
            match previous.iter().position(|module| module == dependency) {
                Some(index) => previous[..=index].to_vec(),
                None => vec![dependency.into()],
            },
        )
    }

    fn save_executed_module(&self, mut row: ModuleRecord) -> Result<()> {
        row.source_hash = self.source_record(&row.path)?.and_then(|file| file.semantic_hash);
        row.code = code_version(self, &row)?;
        self.save_module(&row)?;
        if let Some(wave) = self.module_wave.borrow_mut().as_mut() {
            wave.finish(&row)?;
        }
        Ok(())
    }

    pub(super) fn module_names_unconfirmed(&self, name: &str) -> bool {
        self.module_wave.borrow().as_ref().is_some_and(|wave| wave.unconfirmed_names(name))
    }

    pub(crate) fn awaiting_module_names(&self) -> bool {
        self.module_wave
            .borrow()
            .as_ref()
            .is_some_and(Wave::awaiting_names)
    }

    fn link_module(&self, caller: &str, required: &str, callable: bool) -> Result<()> {
        let activated = match self.module_wave.borrow_mut().as_mut() {
            Some(wave) => wave.link(caller, required, callable)?.into_iter()
                .map(|name| (!wave.dirty(&name), name)).collect::<Vec<_>>(),
            None => return Ok(()),
        };
        for (memo, name) in activated {
            if let Some(row) = self.module_definition(&name)? {
                self.file(&row.path)?;
                if memo {
                    self.cell_activate_module(&name)?;
                }
            }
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

    pub(crate) fn module_attempt_error(&self, name: &str) -> Result<Option<String>> {
        self.module_failure_text(name, true)
    }

    /// The cause of the module's failed execution, without its position.
    pub(crate) fn module_failure_cause(&self, name: &str) -> Result<Option<String>> {
        self.module_failure_text(name, false)
    }

    fn module_failure_text(&self, name: &str, located: bool) -> Result<Option<String>> {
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
        // Located like the failure of a fresh execution, so a requiring module
        // reports the same single cause at its origin, warm or cold.
        let message = self.cell_error_message(&candidate)?;
        Ok(Some(
            if located && site.code == Some(DiagnosticCode::ModuleFailure) {
                format!("{}:{}: {message}", site.location.path, site.location.line)
            } else {
                message
            },
        ))
    }

    pub(crate) fn clear_module_attempt_errors(&self, name: &str) -> Result<()> {
        for (key, _) in self.module_attempt_errors(name)? {
            self.cell_delete_name(&key)?;
        }
        Ok(())
    }

    pub(crate) fn record_failed_execution(
        &self,
        name: &str,
        path: &str,
        error: &CellId,
        dependency: Option<&str>,
    ) -> Result<()> {
        let blocked = dependency.is_some();
        if self.source_record(path)?.is_none() {
            return Ok(());
        }
        let mut row = self.module_definition(name)?.unwrap_or_default();
        self.cell_invalidate_failed_names(name, path, error, true)?;
        row.name = name.into();
        row.path = path.into();
        row.output = None;
        row.callables.clear();
        row.syntax_origin = None;
        let required = match dependency {
            Some(dependency) => self.blocked_module_required(name, dependency)?,
            None => self.take_module_required(name),
        };
        row.required = Some(required);
        row.inputs = if blocked {
            row.inputs.current(self)?
        } else {
            self.take_module_inputs(name)
        };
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

    pub(crate) fn observe_required_module(&self, module: &str, failed: bool) -> Result<()> {
        if !self.saved_rebuild.get() {
            return Ok(());
        }
        let Some((caller, factory)) = self.saved_name_context() else {
            return Ok(());
        };
        // The builder's outer factory scope also surrounds direct planner
        // steps; only a real module or callable invocation executes require.
        if caller == module || (factory && self.call_frames.borrow().is_empty()) {
            return Ok(());
        }
        self.link_module(&caller, module, failed && !factory)?;
        self.module_required.borrow_mut().entry(caller).or_default().insert(module);
        if failed && !factory {
            self.record_code_input(
                CodeInput::CallableModule(module.into()),
                self.callable_version(module)?,
            );
        }
        Ok(())
    }

    /// Lua catches cycles on its active stack. A memo can hide part of that
    /// stack, so check an edge that could close a path through cached requires.
    pub(crate) fn required_cycle(
        &self,
        required: &str,
        may_execute: bool,
    ) -> Result<Option<Vec<String>>> {
        let Some((caller, false)) = self.saved_name_context() else {
            return Ok(None);
        };
        let state = self.module_wave.borrow();
        let Some(wave) = state
            .as_ref()
            .filter(|wave| wave.may_close_cached_cycle(&caller, required))
        else {
            return Ok(None);
        };
        let mut previous = HashMap::<String, Option<String>>::from([(required.to_owned(), None)]);
        let mut pending = vec![required.to_owned()];
        while let Some(name) = pending.pop() {
            crate::interrupt::check()?;
            crate::interrupt::count_work(crate::interrupt::WorkKind::ModuleVisits);
            if name == caller {
                let mut path = vec![caller.clone()];
                while let Some(parent) = previous[path.last().expect("cycle path")].as_ref() {
                    path.push(parent.clone());
                }
                path.reverse();
                path.push(required.into());
                if may_execute && wave.running_root() {
                    // This is a new path from an executing entrypoint. Let
                    // Lua follow it so the diagnostic gets the closing site.
                    drop(state);
                    return self.rerun_cycle_memo(required);
                }
                return Ok(Some(path));
            }
            if wave.dirty(&name) {
                continue;
            }
            if let Some(record) = self.module_definition(&name)? {
                for child in record.required.into_iter().flatten().rev() {
                    if let std::collections::hash_map::Entry::Vacant(slot) = previous.entry(child.clone()) {
                        slot.insert(Some(name.clone()));
                        pending.push(child);
                    }
                }
            }
        }
        Ok(None)
    }

    fn rerun_cycle_memo(&self, name: &str) -> Result<Option<Vec<String>>> {
        if let Some(wave) = self.module_wave.borrow_mut().as_mut() {
            wave.rerun(name)?;
        }
        Ok(None)
    }

    pub(crate) fn module_get(&self, name: &str, path: &str) -> Result<ModuleInfo> {
        self.file(path)?;
        let planned = self.module_wave.borrow().is_some();
        if !self.read_only && !planned {
            for path in self.module_sources(vec![name.into()])? {
                self.file(&path)?;
            }
        }
        if let Some(cycle) = self.required_cycle(name, true)? {
            return Ok(ModuleInfo { cycle: Some(cycle), ..Default::default() });
        }
        self.observe_required_module(name, false)?;
        let mut file = self.source_record(path)?.ok_or("missing module source")?;
        let cached = self.module_definition(name)?;
        let dirty = self.module_wave.borrow().as_ref().is_some_and(|wave| wave.dirty(name));
        if let Some(error) = file.syntax.first() {
            if self.saved_rebuild.get() {
                let saved = cached.as_ref().is_some_and(|row| {
                    row.source_hash == file.semantic_hash && row.syntax_origin.as_deref() == Some(name)
                });
                if dirty || !saved {
                    self.record_syntax_failure(name, path, None, None)?;
                }
                self.observe_required_module(name, true)?;
            }
            return Ok(ModuleInfo {
                error: Some(syntax_cause(name, &error.message)),
                ..Default::default()
            });
        }
        let mut policy = self.code_policy(&mut file)?;
        policy.conservative = policy.module_conservative.take().unwrap_or(policy.conservative);
        if let Some(row) = cached.as_ref().filter(|row| {
            !dirty && row.path == path && row.source_hash == file.semantic_hash && row.required.is_some()
        }) {
            if planned || row.inputs == row.inputs.current(self)? {
                row.inputs.observe(self)?;
                let error = if row.output.is_none() { self.module_attempt_error(name)? } else { None };
                if error.is_some() {
                    self.observe_required_module(name, true)?;
                }
                return Ok(ModuleInfo { output: row.output.clone(), policy: Some(policy), error, ..Default::default() });
            }
        }
        if !self.read_only {
            // Keep the old exact keys for the declaration scope to replace.
            self.save_module(&ModuleRecord {
                name: name.into(),
                path: path.into(),
                exports: self.module_export_names(name)?,
                conservative: policy.conservative.clone(),
                ..Default::default()
            })?;
        }
        Ok(ModuleInfo { policy: Some(policy), ..Default::default() })
    }

    fn syntax_failure_cause(&self, origin: &str) -> Result<Option<String>> {
        let Some(module) = self.module_definition(origin)? else {
            return Ok(None);
        };
        let Some(file) = self.source_record(&module.path)? else {
            return Ok(None);
        };
        Ok(file
            .syntax
            .first()
            .map(|error| syntax_cause(origin, &error.message)))
    }

    /// Replace a failed module's executable result and names in the saved writer.
    /// Existing Name users reselect the resulting error through the ordinary wave.
    pub(crate) fn record_syntax_failure(
        &self,
        name: &str,
        path: &str,
        dependency: Option<&str>,
        message: Option<&str>,
    ) -> Result<bool> {
        let Some(file) = self.source_record(path)? else {
            return Ok(false);
        };
        let mut row = self.module_definition(name)?.unwrap_or_default();
        let observed = self.module_inputs.borrow().get(name).cloned();
        let (origin, cause, diagnostics) = if let Some(first) = file.syntax.first() {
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
            (
                name.to_owned(),
                syntax_cause(name, &first.message),
                diagnostics,
            )
        } else {
            let executed = self.module_required.borrow();
            let imports = dependency
                .into_iter()
                .chain(executed.get(name).into_iter().flat_map(|required| &required.ordered).map(String::as_str))
                .chain(row.required.iter().flatten().map(String::as_str))
                .chain(
                    observed
                        .iter()
                        .flat_map(|inputs| inputs.callables.keys().map(String::as_str)),
                )
                .chain(row.inputs.callables.keys().map(String::as_str));
            let mut blocked = None;
            for dependency in imports {
                let Some(origin) = self
                    .module_definition(dependency)?
                    .and_then(|row| row.syntax_origin)
                else {
                    continue;
                };
                if let Some(cause) = self.syntax_failure_cause(&origin)? {
                    if message != Some(cause.as_str()) {
                        continue;
                    }
                    blocked = Some((origin, cause));
                    break;
                }
            }
            let Some((origin, cause)) = blocked else {
                return Ok(false);
            };
            let mut diagnostic = DiagnosticSite::from(DeclarationLocation {
                path: path.into(),
                line: 1,
            });
            diagnostic.code = Some(DiagnosticCode::LuaSyntaxDependency);
            (origin, cause.clone(), vec![(cause, diagnostic)])
        };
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
        let root = self.syntax_error_cell(&cause)?;
        self.cell_invalidate_failed_names(name, path, &root, false)?;
        row.name = name.into();
        row.path = path.into();
        row.output = None;
        row.callables.clear();
        if let Some(inputs) = observed {
            row.inputs.callables.extend(inputs.callables);
        }
        row.inputs = row.inputs.current(self)?;
        row.syntax_origin = Some(origin);
        let required = match dependency {
            Some(dependency) => self.blocked_module_required(name, dependency)?,
            None => self.take_module_required(name),
        };
        row.required = Some(required);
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
            true,
        )?;
        for (key, cell, construction) in capture.roots {
            self.cell_put_name(
                &key,
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        NameOwner::from_module(result.name.clone()),
                        NameProvenance::ModuleReturn(DeclarationLocation {
                            path: result.path.clone(),
                            line: 1,
                        }),
                    )
                    .with_construction(construction),
                },
            )?;
        }
        let required = self.take_module_required(&result.name);
        let mut callables = result.callables;
        for callable in callables.values_mut() {
            self.position_callable(callable, true)?;
        }
        self.save_executed_module(ModuleRecord {
            exports: self.cell_module_exports(&result.name)?,
            inputs: self.take_module_inputs(&result.name),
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
            required: Some(required),
            conservative: result.conservative,
            ..Default::default()
        })?;
        Ok(output)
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
                namespace: NameNamespace::Public(namespace),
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
        if let Some(callable) = &callable {
            self.observe_namespace_callable(&callable.key)?;
        }
        Ok(callable)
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

    /// An actually executed current return grants an address; source alone does not.
    pub(crate) fn saved_namespace_return(&self, name: &str) -> Result<Option<String>> {
        let Some(ModuleRecord {
            path,
            output: Some(ModuleOutput::Namespace(view)),
            ..
        }) = self.module_definition(name)?
        else {
            return Ok(None);
        };
        let Some(file) = self.source_record(&path)? else {
            return Ok(None);
        };
        if file.disk_hash.is_none() || !file.syntax.is_empty() {
            return Ok(None);
        }
        if !self.cell_errors(Some(&path))?.is_empty() {
            return Ok(None);
        }
        Ok(view.namespace.public().map(str::to_owned))
    }
    pub(crate) fn module_return(
        &self,
        path: &str,
    ) -> Result<Option<(CellInput, Option<crate::scope::Import>)>> {
        let path = self.canonical_file_path(path);
        for module in self.module_inventory()? {
            if self.canonical_file_path(&module.path) != path {
                continue;
            }
            let Some(file) = self.source_record(&module.path)? else {
                return Ok(None);
            };
            if file.disk_hash.is_none() {
                return Ok(None);
            }
            if let Some(error) = file.syntax.first() {
                return Err(syntax_cause(&module.name, &error.message).into());
            }
            if let Some(origin) = self
                .module_definition(&module.name)?
                .and_then(|module| module.syntax_origin)
            {
                if let Some(cause) = self.syntax_failure_cause(&origin)? {
                    return Err(cause.into());
                }
            }
            if let Some(ModuleRecord {
                output:
                    Some(ModuleOutput::Symbolic {
                        input,
                        shape: LogicalShape::Dimension,
                        view,
                        ..
                    }),
                ..
            }) = self.module_definition(&module.name)?
            {
                return Ok(Some((input, view)));
            }
        }
        Ok(None)
    }

    pub(crate) fn returned_view_paths(&self) -> Result<Vec<String>> {
        let mut paths = Vec::new();
        for module in self.module_inventory()? {
            if self.module_definition(&module.name)?.is_some_and(|module| {
                matches!(
                    module.output,
                    Some(ModuleOutput::Symbolic {
                        shape: LogicalShape::Dimension,
                        ..
                    })
                )
            }) {
                paths.push(module.path);
            }
        }
        Ok(paths)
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
        if let Some(wave) = self.module_wave.borrow_mut().as_mut() {
            wave.start(module, path);
        }
        self.module_files
            .borrow_mut()
            .insert(module.into(), self.canonical_file_path(path));
    }

    pub(crate) fn module_execution_finished(&self, name: &str) {
        if let Some(wave) = self.module_wave.borrow_mut().as_mut() {
            wave.leave(name);
        }
    }

    /// A file-scope fact recorded while the builder executes a module names that
    /// module's file. Scripts have no executed module file.
    pub(crate) fn check_executing_file(&self, path: &str) -> Result<()> {
        let Some((module, false)) = self.saved_name_context() else {
            return Ok(());
        };
        let files = self.module_files.borrow();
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
            tx.open_table(MODULES)
                .map_err(|error| CoreError::Storage(error.to_string()))?
                .get(name)
                .map_err(|error| CoreError::Storage(error.to_string()))?
                .map(|row| decode(row.value()))
                .transpose()
        })
    }

    pub(super) fn save_module(&self, module: &ModuleRecord) -> Result<()> {
        self.ensure_project()?;
        if self.module_definition(&module.name)?.as_ref() == Some(module) {
            return Ok(());
        }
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

    pub(super) fn delete_module(&self, name: &str) -> Result<()> {
        if self.module_definition(name)?.is_none() {
            return Ok(());
        }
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
            Ok(())
        })?;
        self.project
            .borrow_mut()
            .as_mut()
            .unwrap()
            .semantic_revision += 1;
        self.changed.set(true);
        Ok(())
    }

    pub(crate) fn module_inventory(&self) -> Result<Vec<ModuleInventory>> {
        Ok(self.module_records()?.into_iter().map(|module| ModuleInventory {
            name: module.name,
            path: module.path,
            requires: module.required.unwrap_or_default(),
            conservative: module.conservative,
        }).collect())
    }

    fn module_records(&self) -> Result<Vec<ModuleRecord>> {
        read!(self, tx, {
            let table = tx.open_table(MODULES).map_err(|error| CoreError::Storage(error.to_string()))?;
            let mut rows = Vec::new();
            for row in table.iter().map_err(|error| CoreError::Storage(error.to_string()))? {
                let (_, data) = row.map_err(|error| CoreError::Storage(error.to_string()))?;
                rows.push(decode(data.value())?);
            }
            Ok(rows)
        })
    }

    fn module_sources(&self, mut todo: Vec<String>) -> Result<BTreeSet<String>> {
        let mut seen = HashSet::new();
        let mut paths = BTreeSet::new();
        while let Some(name) = todo.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(module) = self.module_definition(&name)? {
                paths.insert(module.path);
                todo.extend(module.required.into_iter().flatten());
            }
        }
        Ok(paths)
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
            let source::RegionOwner::Name { key, declared_by } = owner;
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

#[cfg(test)]
mod code_observation_tests {
    use super::*;
    struct Fixture {
        root: std::path::PathBuf,
        db: std::rc::Rc<Store>,
        child: std::path::PathBuf,
        parent: std::path::PathBuf,
    }
    impl Fixture {
        fn new(output: ModuleOutput) -> Self {
            let root = std::env::temp_dir().join(format!(
                "typeql-module-code-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&root).unwrap();
            let child = root.join("child.lua");
            let parent = root.join("parent.lua");
            std::fs::write(&child, "return 1\n").unwrap();
            std::fs::write(&parent, "local child=require('child');return child\n").unwrap();
            let db = Store::memory().unwrap();
            db.prepare(root.to_str().unwrap(), "engine").unwrap();
            db.file(child.to_str().unwrap()).unwrap();
            db.file(parent.to_str().unwrap()).unwrap();
            db.save_executed_module(ModuleRecord {
                required: Some(vec![]),
                name: "child".into(),
                path: child.to_string_lossy().into(),
                output: Some(output),
                ..Default::default()
            })
            .unwrap();
            db.save_executed_module(ModuleRecord {
                name: "parent".into(),
                path: parent.to_string_lossy().into(),
                required: Some(vec!["child".into()]),
                ..Default::default()
            }).unwrap();
            Self {
                root,
                db,
                child,
                parent,
            }
        }
        fn parent_dirty(&self) -> bool {
            Wave::prepare(&self.db, ModulePath {
                name: "parent".into(),
                path: self.parent.to_string_lossy().into(),
            }).unwrap().dirty("parent")
        }
        fn edit(&self) {
            self.db.commit().unwrap();
            std::fs::write(&self.child, "return 2\n").unwrap();
            self.db.start_command().unwrap();
            self.db
                .prepare(self.root.to_str().unwrap(), "engine")
                .unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    fn namespace() -> ModuleOutput {
        ModuleOutput::Namespace(crate::scope::Import {
            namespace: "demo".into(),
            views: vec![],
        })
    }
    #[test]
    fn repeated_module_get_is_noop() {
        let fixture = Fixture::new(namespace());
        let db = &fixture.db;
        let path = fixture.root.join("fresh.lua");
        std::fs::write(&path, "return true").unwrap();
        let path = path.to_str().unwrap();
        db.module_get("fresh", path).unwrap();
        let writes = db.row_writes.get();
        db.module_get("fresh", path).unwrap();
        assert_eq!(
            db.row_writes.get(),
            writes,
            "existing module registration is read-only"
        );
    }
    #[test]
    fn cell_exports_do_not_change_consumer_executable_version() {
        let fixture = Fixture::new(namespace());
        assert!(!fixture.parent_dirty());
        fixture.edit();
        assert!(!fixture.parent_dirty());
    }
    #[test]
    fn scalar_import_changes_consumer_executable_version() {
        let fixture = Fixture::new(ModuleOutput::Literal(crate::datum::Datum::Integer(1)));
        assert!(!fixture.parent_dirty());
        fixture.edit();
        assert!(fixture.parent_dirty());
    }
    #[test]
    fn callable_import_changes_consumer_executable_version() {
        let fixture = Fixture::new(ModuleOutput::Callable(CallableKey {
            module: "child".into(),
            selector: "helper".into(),
        }));
        assert!(!fixture.parent_dirty());
        fixture.edit();
        assert!(fixture.parent_dirty());
    }
    #[test]
    fn canonical_modules_keep_identity_ownership_and_deletion_without_directory_copies(
    ) -> Result<()> {
        let db = Store::memory()?;
        let export = CellNameKey::object("fixture", "side_effect");
        db.save_module(&ModuleRecord {
            name: "fixture".into(),
            path: "/fixture.lua".into(),
            code: "v1".into(),
            exports: vec![export.clone()],
            ..Default::default()
        })?;
        db.commit()?;
        db.begin()?;
        assert!(db.module_definition("fixture")?.is_some());
        read!(db, tx, {
            assert!(tx
                .open_table(MODULES)
                .unwrap()
                .get("fixture")
                .unwrap()
                .is_some());
            Ok(())
        })?;
        db.delete_module("fixture")?;
        assert!(db.module_definition("fixture")?.is_none());
        assert!(db.module_inventory()?.is_empty());
        assert!(db.module_export_names("fixture")?.is_empty());
        db.abort()?;
        db.begin()?;
        assert!(db.module_definition("fixture")?.is_some());
        Ok(())
    }
}

#[cfg(test)]
mod returned_dimension_tests {
    use super::*;
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind},
        values::{Completed, SetPlan, StaticType, Value as OwnedValue},
        Type,
    };
    #[test]
    fn anonymous_module_return_uses_export_users_and_retires_with_its_module() {
        let root = std::env::temp_dir().join(format!(
            "typeql-return-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("model.lua");
        std::fs::write(&path, "return true\n").unwrap();
        let db = Store::memory().unwrap();
        db.prepare(root.to_str().unwrap(), "engine").unwrap();
        db.file(path.to_str().unwrap()).unwrap();
        let dtype = Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
        let cell = db
            .cell_put(&CellFormula {
                operation: crate::storage::cell_operation::Operation::fixture(
                    "anonymous-return-fixture".into(),
                    crate::storage::cell_operation::Datum::Integer(1),
                ),
                inputs: vec![],
            })
            .unwrap();
        db.cell_complete(
            &cell,
            &Completed::new(
                OwnedValue::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: None,
                },
                StaticType::Set(dtype),
            )
            .unwrap(),
        )
        .unwrap();
        db.saved_names_begin("model").unwrap();
        db.saved_name_scope("model", false, true).unwrap();
        db.save_module_return(
            ModuleSave {
                name: "model".into(),
                path: path.to_string_lossy().into(),
                output: ModuleInput::Symbolic {
                    input: DimensionInput::Cell { cell: cell.clone() },
                    shape: LogicalShape::Dimension,
                    view: None,
                    construction: None,
                },
                callables: Default::default(),
                conservative: vec![],
            },
            |input| match input {
                DimensionInput::Cell { cell } => Ok(CellInput::Cell(cell)),
                _ => unreachable!(),
            },
        )
        .unwrap();
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        db.cell_collect_garbage().unwrap();
        assert_eq!(db.cell_refcount(&cell).unwrap(), 1);
        let (CellInput::Name(key), _) = db.module_return(path.to_str().unwrap()).unwrap().unwrap()
        else {
            panic!("return must retain a live Name")
        };
        assert!(db.cell_module_exports("model").unwrap().contains(&key));
        assert_eq!(db.cell_get_name(&key).unwrap().unwrap().cell, cell);
        let cached = db.module_get("model", path.to_str().unwrap()).unwrap();
        assert!(
            matches!(cached.output,Some(ModuleOutput::Symbolic{input:CellInput::Name(name),..}) if name==key)
        );
        db.saved_names_begin("model").unwrap();
        db.saved_name_scope("model", false, true).unwrap();
        db.save_module_return(
            ModuleSave {
                name: "model".into(),
                path: path.to_string_lossy().into(),
                output: ModuleInput::Literal(crate::datum::Datum::Boolean(true)),
                callables: Default::default(),
                conservative: vec![],
            },
            |_| unreachable!(),
        )
        .unwrap();
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        db.cell_collect_garbage().unwrap();
        assert!(db.cell_get_name(&key).unwrap().is_none());
        assert!(db.formula(&cell).unwrap().is_none());
        assert!(db.module_return(path.to_str().unwrap()).unwrap().is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
