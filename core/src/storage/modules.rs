//! Execution records keyed by module name. Semantic exports remain live Names.
use super::*;
#[cfg(test)]
use crate::lua_boundary::ModuleInput;
use crate::lua_boundary::{
    CallableCode, CallableKey, DimensionInput, LogicalShape, ModuleInfo, ModuleOutput, ModuleSave,
    OutputKey, OutputTables,
};
use crate::CoreError;
use std::collections::{BTreeMap, BTreeSet};
pub(super) const MODULES: TableDefinition<&str, &[u8]> = TableDefinition::new("modules");

#[derive(Default, PartialEq, Serialize, Deserialize)]
pub(super) struct ModuleRecord {
    pub name: String,
    pub path: String,
    pub code: String,
    pub output: Option<ModuleOutput>,
    pub callables: BTreeMap<String, CallableCode>,
    pub requires: Vec<String>,
    /// Modules the last execution required, in call order. `None` before an
    /// execution finished: the static requires are used instead.
    pub required: Option<Vec<String>>,
    pub conservative: Vec<String>,
    pub exports: Vec<CellNameKey>,
    pub(super) syntax_origin: Option<String>,
    pub(super) inputs: CodeInputs,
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

/// Rebuild-local view of the ordinary code inputs in the existing module rows.
pub struct ModulePlan {
    root: Option<String>,
    candidates: BTreeMap<String, String>,
    inputs: BTreeMap<String, BTreeSet<String>>,
    users: BTreeMap<String, BTreeSet<String>>,
    pending: BTreeSet<String>,
    attempted: BTreeSet<String>,
    run_project: bool,
}

impl ModulePlan {
    pub(crate) fn new(db: &Store, root: Option<ModulePath>) -> Result<Self> {
        let mut candidates: BTreeMap<_, _> = db
            .module_inventory()?
            .into_iter()
            .map(|module| (module.name, module.path))
            .collect();
        let root = root.map(|root| {
            candidates.insert(root.name.clone(), root.path);
            root.name
        });
        let mut plan = Self {
            root,
            candidates,
            inputs: BTreeMap::new(),
            users: BTreeMap::new(),
            pending: BTreeSet::new(),
            attempted: BTreeSet::new(),
            run_project: true,
        };
        db.module_changes.borrow_mut().clear();
        for (name, path) in &plan.candidates {
            let inputs = db.module_inputs_for_plan(name, path)?;
            for input in &inputs {
                plan.users
                    .entry(input.clone())
                    .or_default()
                    .insert(name.clone());
            }
            plan.inputs.insert(name.clone(), inputs);
            if db.module_needs_execution(name, path)? {
                plan.pending.insert(name.clone());
            }
        }
        Ok(plan)
    }

    fn refresh(&mut self, db: &Store) -> Result<()> {
        let changed = std::mem::take(&mut *db.module_changes.borrow_mut());
        let mut affected = BTreeSet::new();
        let mut queue = changed.into_iter().collect::<Vec<_>>();
        while let Some(name) = queue.pop() {
            if !affected.insert(name.clone()) {
                continue;
            }
            queue.extend(self.users.get(&name).into_iter().flatten().cloned());
        }
        for name in affected {
            if !self.candidates.contains_key(&name) {
                let Some(record) = db.module_definition(&name)? else {
                    continue;
                };
                self.candidates.insert(name.clone(), record.path);
            }
            let path = &self.candidates[&name];
            let inputs = db.module_inputs_for_plan(&name, path)?;
            let previous = self.inputs.remove(&name).unwrap_or_default();
            for input in previous.difference(&inputs) {
                self.users.get_mut(input).unwrap().remove(&name);
            }
            for input in inputs.difference(&previous) {
                self.users
                    .entry(input.clone())
                    .or_default()
                    .insert(name.clone());
            }
            self.inputs.insert(name.clone(), inputs);
            if !self.attempted.contains(&name) && db.module_needs_execution(&name, path)? {
                self.pending.insert(name);
            } else {
                self.pending.remove(&name);
            }
        }
        Ok(())
    }

    pub(crate) fn next(&mut self, db: &Store) -> Result<ModuleStep> {
        self.refresh(db)?;
        let Some(mut name) = self.pending.first().cloned() else {
            return Ok(if std::mem::take(&mut self.run_project) {
                if let Some(root) = &self.root {
                    for module in db.retire_unreachable_modules(root)? {
                        // A retired module runs again only through a `require`.
                        self.candidates.remove(&module);
                        self.attempted.insert(module);
                    }
                }
                ModuleStep::Project
            } else {
                ModuleStep::Complete
            });
        };
        let mut visited = BTreeSet::new();
        while visited.insert(name.clone()) {
            let Some(dependency) = self.inputs[&name]
                .iter()
                .find(|input| self.pending.contains(*input))
            else {
                break;
            };
            name = dependency.clone();
        }
        self.pending.remove(&name);
        self.attempted.insert(name.clone());
        let module = ModulePath {
            path: self.candidates[&name].clone(),
            name,
        };
        // A module over a failed dependency executes like in a cold build:
        // its `require` fails there, and modules after it are not reached.
        self.run_project = true;
        Ok(ModuleStep::Execute(module))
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

pub(super) fn code_version(db: &Store, path: &str, seen: &mut HashSet<String>) -> Result<String> {
    if !seen.insert(path.into()) {
        return Ok(String::new());
    }
    let Some(mut file) = db.source_record(path)? else {
        return Ok(String::new());
    };
    #[derive(Serialize)]
    enum RequireVersion {
        Unavailable,
        Code(String, CodeInputs),
    }
    let mut imports = BTreeMap::new();
    // Every require is a dependency, even when its result is unused (§4.3).
    for name in db.code_policy(&mut file)?.imports {
        let Some(module) = db.module_definition(&name)? else {
            imports.insert(name, RequireVersion::Unavailable);
            continue;
        };
        if !module.symbolic_output() {
            imports.insert(
                name,
                RequireVersion::Code(
                    code_version(db, &module.path, seen)?,
                    module.inputs.current(db)?,
                ),
            );
        }
    }
    Ok(format!(
        "{:x}",
        Sha256::digest(canonical_key(&(file.semantic_hash, imports))?)
    ))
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

    /// A cold build executes only the modules its entry point reaches through
    /// executed `require` calls. Other modules and all their names retire.
    pub(crate) fn retire_unreachable_modules(&self, root: &str) -> Result<Vec<String>> {
        let mut reachable = BTreeSet::new();
        let mut pending = vec![root.to_owned()];
        while let Some(name) = pending.pop() {
            if !reachable.insert(name.clone()) {
                continue;
            }
            if let Some(row) = self.module_definition(&name)? {
                pending.extend(row.required.unwrap_or(row.requires));
                pending.extend(row.inputs.callables.into_keys());
            }
        }
        let mut retired = Vec::new();
        for module in self.module_inventory()? {
            if !reachable.contains(&module.name) {
                self.delete_module(&module.name)?;
                retired.push(module.name);
            }
        }
        Ok(retired)
    }

    fn module_inputs_for_plan(&self, name: &str, path: &str) -> Result<BTreeSet<String>> {
        let mut inputs = if let Some(mut file) = self.source_record(path)? {
            self.code_policy(&mut file)?
                .imports
                .into_iter()
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        };
        if let Some(record) = self.module_definition(name)? {
            inputs.extend(record.inputs.callables.into_keys());
        }
        Ok(inputs)
    }

    fn module_needs_execution(&self, name: &str, path: &str) -> Result<bool> {
        if !self
            .source_record(path)?
            .is_some_and(|file| file.active_hash.is_some())
        {
            return Ok(false);
        }
        let Some(row) = self.module_definition(name)? else {
            return Ok(true);
        };
        Ok(row.path != path
            || row.code != code_version(self, path, &mut HashSet::new())?
            || row.inputs != row.inputs.current(self)?)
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
        let Some(mut file) = self.source_record(path)? else {
            return Ok(());
        };
        let mut row = self.module_definition(name)?.unwrap_or_default();
        self.cell_invalidate_failed_names(name, path, error, true)?;
        row.name = name.into();
        row.path = path.into();
        row.code = code_version(self, path, &mut HashSet::new())?;
        row.output = None;
        row.callables.clear();
        row.requires = self.code_policy(&mut file)?.imports;
        row.syntax_origin = None;
        row.required = Some(match dependency {
            Some(dependency) => self.blocked_module_required(name, dependency)?,
            None => self.take_module_required(name),
        });
        row.inputs = if blocked {
            row.inputs.current(self)?
        } else {
            self.take_module_inputs(name)
        };
        self.save_module(&row)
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
                None => {}
            }
        }
        Ok(false)
    }

    pub(crate) fn observe_required_module(&self, module: &str, failed: bool) -> Result<()> {
        if !self.saved_rebuild.get() {
            return Ok(());
        }
        let Some((caller, false)) = self.saved_name_context() else {
            return Ok(());
        };
        if caller == module {
            return Ok(());
        }
        // Static requires already contribute to the caller's code version.
        // A dynamic require and an observed failure are executable inputs.
        if failed
            || self
                .module_definition(&caller)?
                .is_some_and(|row| !row.requires.iter().any(|name| name == module))
        {
            self.record_code_input(
                CodeInput::CallableModule(module.into()),
                self.callable_version(module)?,
            );
        }
        Ok(())
    }

    pub(crate) fn module_get(&self, name: &str, path: &str) -> Result<ModuleInfo> {
        if self.saved_rebuild.get() {
            if let Some((caller, _)) = self
                .saved_name_context()
                .filter(|(caller, _)| caller != name)
            {
                let mut required = self.module_required.borrow_mut();
                let required = required.entry(caller).or_default();
                if !required.iter().any(|module| module == name) {
                    required.push(name.into());
                }
            }
        }
        self.file(path)?;
        if !self.read_only {
            for path in self.module_sources(vec![name.into()])? {
                self.file(&path)?;
            }
        }
        let mut file = self.source_record(path)?.ok_or("missing module source")?;
        let cached = self.module_definition(name)?;
        if let Some(error) = file.syntax.first() {
            if self.saved_rebuild.get() {
                self.record_syntax_failure(name, path, None, None)?;
                self.observe_required_module(name, true)?;
            }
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
        let code = code_version(self, path, &mut HashSet::new())?;
        if let Some(row) = cached.filter(|row| row.path == path && row.code == code) {
            if row.inputs == row.inputs.current(self)? {
                row.inputs.observe(self)?;
                let error = if row.output.is_none() {
                    self.module_attempt_error(name)?
                } else {
                    None
                };
                self.observe_required_module(name, error.is_some())?;
                return Ok(ModuleInfo {
                    output: row.output,
                    policy: Some(policy),
                    error,
                });
            }
        }
        if !self.read_only {
            // Record the current attempt so a repair to previously successful
            // bytes still schedules work after a failed command or restart.
            self.save_module(&ModuleRecord {
                name: name.into(),
                path: path.into(),
                code,
                exports: self.cell_module_exports(name)?,
                requires: policy.imports.clone(),
                conservative: policy.conservative.clone(),
                ..Default::default()
            })?;
        }
        self.observe_required_module(name, false)?;
        Ok(ModuleInfo {
            policy: Some(policy),
            ..Default::default()
        })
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
        let Some(mut file) = self.source_record(path)? else {
            return Ok(false);
        };
        let mut row = self.module_definition(name)?.unwrap_or_default();
        let policy = self.code_policy(&mut file)?;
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
            let imports = dependency
                .into_iter()
                .chain(policy.imports.iter().map(String::as_str))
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
        row.code = code_version(self, path, &mut HashSet::new())?;
        row.output = None;
        row.callables.clear();
        row.requires = policy.imports;
        if let Some(inputs) = observed {
            row.inputs.callables.extend(inputs.callables);
        }
        row.inputs = row.inputs.current(self)?;
        row.syntax_origin = Some(origin);
        row.required = Some(match dependency {
            Some(dependency) => self.blocked_module_required(name, dependency)?,
            None => {
                self.take_module_required(name);
                Vec::new()
            }
        });
        self.save_module(&row)?;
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
        let code = code_version(self, &result.path, &mut HashSet::new())?;
        let mut callables = result.callables;
        for callable in callables.values_mut() {
            self.position_callable(callable, true)?;
        }
        self.save_module(&ModuleRecord {
            exports: self.cell_module_exports(&result.name)?,
            inputs: self.take_module_inputs(&result.name),
            name: result.name.clone(),
            path: result.path,
            code,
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
            requires: result.requires,
            required: Some(self.take_module_required(&result.name)),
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

    /// Execution metadata for the ordinary Lua functions visible when a
    /// command begins. No cell value or type crosses this boundary.
    pub(crate) fn namespace_callables(
        &self,
    ) -> Result<Vec<crate::lua_boundary::NamespaceCallable>> {
        use crate::lua_boundary::NamespaceCallable;
        use crate::storage::{cell_operation::Operation, NameNamespace};
        let mut result = Vec::new();
        for (address, binding) in self.cell_namespace_functions()? {
            let CellNameKey::Object {
                namespace: NameNamespace::Public(namespace),
                name,
            } = address
            else {
                continue;
            };
            let Some(formula) = self.formula(&binding.cell)? else {
                continue;
            };
            let Operation::CodeExport(key) = formula.operation else {
                continue;
            };
            if let Some(code) = self.module_callable(&key)? {
                result.push(NamespaceCallable {
                    namespace,
                    name,
                    owner: binding.metadata.owner().into(),
                    key,
                    code,
                });
            }
        }
        Ok(result)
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
        self.module_files
            .borrow_mut()
            .insert(module.into(), self.canonical_file_path(path));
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
        self.module_changes.borrow_mut().insert(module.name.clone());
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
        self.module_changes.borrow_mut().insert(name.into());
        self.project
            .borrow_mut()
            .as_mut()
            .unwrap()
            .semantic_revision += 1;
        self.changed.set(true);
        Ok(())
    }

    pub(crate) fn module_inventory(&self) -> Result<Vec<ModuleInventory>> {
        read!(self, tx, {
            let table = tx
                .open_table(MODULES)
                .map_err(|error| CoreError::Storage(error.to_string()))?;
            let mut result = Vec::new();
            for row in table
                .iter()
                .map_err(|error| CoreError::Storage(error.to_string()))?
            {
                let (_, data) = row.map_err(|error| CoreError::Storage(error.to_string()))?;
                let module: ModuleRecord = decode(data.value())?;
                result.push(ModuleInventory {
                    name: module.name,
                    path: module.path,
                    requires: module.requires,
                    conservative: module.conservative,
                });
            }
            Ok(result)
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
                todo.extend(module.requires);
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
            db.save_module(&ModuleRecord {
                name: "child".into(),
                path: child.to_string_lossy().into(),
                output: Some(output),
                ..Default::default()
            })
            .unwrap();
            Self {
                root,
                db,
                child,
                parent,
            }
        }
        fn version(&self) -> String {
            code_version(&self.db, self.parent.to_str().unwrap(), &mut HashSet::new()).unwrap()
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
        let before = fixture.version();
        fixture.edit();
        assert_eq!(before, fixture.version());
    }
    #[test]
    fn scalar_import_changes_consumer_executable_version() {
        let fixture = Fixture::new(ModuleOutput::Literal(crate::datum::Datum::Integer(1)));
        let before = fixture.version();
        fixture.edit();
        assert_ne!(before, fixture.version());
    }
    #[test]
    fn callable_import_changes_consumer_executable_version() {
        let fixture = Fixture::new(ModuleOutput::Callable(CallableKey {
            module: "child".into(),
            selector: "helper".into(),
        }));
        let before = fixture.version();
        fixture.edit();
        assert_ne!(before, fixture.version());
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
                requires: vec![],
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
                requires: vec![],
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
