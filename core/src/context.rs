//! A semantic context for one engine session, owned by its Rust coordinator.
use std::cell::RefCell;
use std::rc::Rc;
pub(crate) struct CoreContext {
    pub store: Rc<crate::storage::Store>,
    pub stats: crate::diagnostics::Stats,
    pub module_graph: RefCell<crate::module_graph::Graph>,
    command: std::cell::Cell<bool>,
    failure: RefCell<Option<crate::error::CoreError>>,
    /// The located failure of the executing module. A declaration batch is a
    /// notification whose reply Lua does not read, so the next request of the
    /// module returns it and the module stops there (semantics §3.3).
    module_failure: RefCell<Option<crate::error::CoreError>>,
    poisoned: std::cell::Cell<bool>,
}
impl Default for CoreContext {
    fn default() -> Self {
        Self::new(crate::storage::Store::memory().expect("create semantic store"))
    }
}
impl CoreContext {
    pub(crate) fn new(store: Rc<crate::storage::Store>) -> Self {
        Self {
            stats: crate::diagnostics::Stats::default(),
            module_graph: RefCell::new(crate::module_graph::Graph::default()),
            command: std::cell::Cell::new(false),
            failure: RefCell::new(None),
            module_failure: RefCell::new(None),
            poisoned: std::cell::Cell::new(false),
            store,
        }
    }
    pub(crate) fn command(&self, command: crate::Transaction) -> Result<(), crate::CoreError> {
        use crate::Transaction;
        match command {
            Transaction::Begin => {
                if self.poisoned.get() {
                    return Err(crate::CoreError::Internal(
                        "semantic command was rolled back; restart its Lua owner".into(),
                    ));
                }
                if self.command.get() {
                    return Err("nested semantic command".into());
                }
                self.store.reset_request();
                self.failure.borrow_mut().take();
                self.module_failure.borrow_mut().take();
                self.store.start_command()?;
                self.command.set(true);
                Ok(())
            }
            Transaction::Commit => self.commit(|| ()),
            Transaction::Abort => {
                self.poisoned.set(true);
                self.command.set(false);
                self.store.abort()?;
                self.store.finish_command()
            }
        }
    }
    pub(crate) fn commit<T>(&self, inspect: impl FnOnce() -> T) -> Result<T, crate::CoreError> {
        self.prepare_commit()?;
        self.store.saved_names_end();
        let inspection = self.store.commit_with(inspect)?;
        self.command.set(false);
        self.store.finish_command()?;
        Ok(inspection)
    }

    pub(crate) fn prepare_commit(&self) -> Result<(), crate::CoreError> {
        if let Some(error) = self.failure.borrow().as_ref() {
            return Err(error.clone());
        }
        if !self.command.get() {
            return Err("no active semantic command".into());
        }
        self.module_graph.borrow_mut().publish_recoveries()
    }

    pub(crate) fn fail(&self, error: crate::error::CoreError) {
        if self.command.get() && error.invalidates_command() && self.failure.borrow().is_none() {
            *self.failure.borrow_mut() = Some(error);
        }
    }
    pub(crate) fn module_failed(&self, error: crate::error::CoreError) {
        self.module_failure.borrow_mut().get_or_insert(error);
    }
    pub(crate) fn module_finished(&self) {
        self.module_failure.borrow_mut().take();
    }
    pub(crate) fn check_module_failure(&self) -> Result<(), crate::CoreError> {
        match self.module_failure.borrow().as_ref() {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }
    pub(crate) fn notification_failed(&self, error: crate::error::CoreError) {
        if self.command.get() && self.failure.borrow().is_none() {
            *self.failure.borrow_mut() = Some(error);
        }
    }
}
fn initial_context() -> Option<Rc<CoreContext>> {
    // Unit tests exercise internal algorithms directly; production entry points
    // must enter an explicitly owned context and never create a hidden database.
    #[cfg(test)]
    {
        Some(Rc::new(CoreContext::default()))
    }
    #[cfg(not(test))]
    {
        None
    }
}
thread_local! {static CURRENT: RefCell<Option<Rc<CoreContext>>> = RefCell::new(initial_context());}
pub(crate) fn with<T>(f: impl FnOnce(&CoreContext) -> T) -> T {
    let context = current();
    f(&context)
}
pub(crate) fn current() -> Rc<CoreContext> {
    CURRENT
        .with(|c| c.borrow().clone())
        .expect("TypeQL requires an explicit Engine context")
}
pub(crate) fn enter<T>(context: Rc<CoreContext>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Rc<CoreContext>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.with(|c| *c.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(CURRENT.with(|c| c.replace(Some(context))));
    f()
}

#[cfg(test)]
mod script_context_tests {
    use crate::{CoreError, Transaction};
    #[test]
    fn script_module_owns_errors_until_the_command_ends() {
        for finish in [Transaction::Commit, Transaction::Abort] {
            let directory = std::env::temp_dir().join(format!(
                "typeql-script-context-{}-{:?}",
                std::process::id(),
                std::time::SystemTime::now()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            let script = directory.join("script.lua");
            std::fs::write(&script, "return true").unwrap();
            let mut engine = crate::Engine::memory().unwrap();
            engine
                .configure(crate::EngineInputs {
                    root: directory.clone(),
                    engine_hash: crate::ENGINE_HASH.into(),
                    ..Default::default()
                })
                .unwrap();
            engine.command(crate::Transaction::Begin).unwrap();
            engine
                .script_module_begin(script.to_str().unwrap())
                .unwrap();
            let root = &engine.0;
            assert_eq!(
                root.store.saved_name_context(),
                Some(("script".into(), false))
            );
            let cell = root
                .store
                .cell_put(&crate::storage::CellFormula {
                    operation: crate::storage::cell_operation::Operation::Error("cause".into()),
                    inputs: vec![],
                })
                .unwrap();
            root.store
                .cell_complete(
                    &cell,
                    &crate::semantic_plan::values::Completed::new(
                        crate::semantic_plan::values::Value::Error("cause".into()),
                        crate::semantic_plan::values::StaticType::Error,
                    )
                    .unwrap(),
                )
                .unwrap();
            root.store
                .cell_publish_error_at(
                    &cell,
                    crate::storage::DeclarationLocation {
                        path: "different-source.lua".into(),
                        line: 4,
                    }
                    .into(),
                    None,
                    "",
                    "failure",
                )
                .unwrap();
            assert_eq!(
                root.store
                    .cell_diagnostic_names(Some("script"))
                    .unwrap()
                    .len(),
                1
            );
            assert!(root
                .store
                .cell_diagnostic_names(Some("different-source.lua"))
                .unwrap()
                .is_empty());
            engine.command(finish).unwrap();
            assert!(engine.0.store.saved_name_context().is_none());
            if finish == Transaction::Abort {
                std::fs::remove_dir_all(directory).unwrap();
                continue;
            }
            engine.command(crate::Transaction::Begin).unwrap();
            assert!(
                engine.0.store.saved_name_context().is_none(),
                "a plain command must not inherit the script owner"
            );
            let unowned = engine
                .module_failure(None, "unowned.lua", "unowned failure", None)
                .unwrap_err();
            assert!(matches!(unowned, CoreError::Internal(_)), "{unowned}");
            assert_eq!(
                engine.command(crate::Transaction::Commit).unwrap_err(),
                unowned,
                "an Internal failure must remain sticky until rollback"
            );
            engine.command(crate::Transaction::Abort).unwrap();
            std::fs::remove_dir_all(directory).unwrap();
        }
    }
}
